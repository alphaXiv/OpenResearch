pub use orx_agents::harness::cursor::*;
use std::path::PathBuf;

use async_trait::async_trait;

use serde::{Deserialize, Serialize};

use serde_json::Value;

use tokio::io::AsyncWriteExt;

use super::detect::HarnessInfo;

use super::options::{HarnessOptions, PermissionMode};

use super::{Harness, OneShot, ResumeAction, TurnFailure, TurnOutcome, TurnResult, TURN_WATCHDOG};

use crate::error::{anyhow, Result};

use crate::local::chat::{set_chat_session_env, ResumeCtx, TurnCtx};

use crate::local::harness::api::{
    find_part_mut, DeliveryState, PromptAnswer, WirePart, WirePrompt, WireToolState,
};

use crate::local::native_store::{self, NativeStore};

use crate::local::opencode::ensure_playbook;

use crate::local::shell_env::prepare_env;

#[async_trait]
impl Harness for Cursor {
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

    async fn adopt(
        &self,
        _chat: &std::sync::Arc<crate::local::chat::ChatHost>,
        adoption: super::Adoption,
    ) -> Result<()> {
        if adoption.resume_at.is_none() || adoption.state["per_turn"] != true {
            return Err(anyhow!("Cursor child has no turn checkpoint"));
        }
        Ok(())
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        self.detect_at(false).await
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        self.detect_at(true).await
    }

    async fn run_turn(&self, ctx: &mut TurnCtx) -> TurnResult {
        run_turn(ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.delivery_state()))
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        let bin = find_cursor().ok_or_else(|| anyhow!("{} is not installed", self.name()))?;
        cursor_one_shot(&bin, request).await
    }

    async fn resume_from_prompt(
        &self,
        _ctx: &ResumeCtx,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        if prompt.kind != "plan" {
            return Ok(ResumeAction::Nothing);
        }
        if !answer.approve && answer.note.as_deref().is_none_or(|s| s.trim().is_empty()) {
            return Ok(ResumeAction::Nothing);
        }
        let note = answer.note.as_deref().filter(|s| !s.trim().is_empty());
        let (text, plan_mode) = if answer.approve {
            let mut text = "Implement the plan.".to_string();
            if let Some(note) = note {
                text.push_str(&format!("\n\nAdditional guidance: {note}"));
            }
            (text, false)
        } else {
            (super::synthesize_resume("plan", answer).0, true)
        };
        Ok(ResumeAction::SendMessage {
            text,
            mode: None,
            plan_mode: Some(plan_mode),
        })
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::cursor_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        vec![native_store::cursor_skills_dir()]
    }
}

async fn run_turn(ctx: &mut TurnCtx) -> Result<()> {
    let (mut child, mut state, mut offset) = if let Some(resume) = &ctx.resume {
        (
            crate::keep::attach(&resume.keep_id).await?,
            serde_json::from_value::<TurnState>(resume.state.clone())?,
            resume.offset,
        )
    } else {
        let bin = find_cursor().ok_or_else(|| {
            anyhow!(
                "cursor-agent not found on PATH — install Cursor CLI and run `agent login` first"
            )
        })?;
        let project = ctx.project.clone();
        let session_id = ctx.session_id.clone();
        let skills_dir = Cursor.session_skills_dir();
        let (repo, _playbook) =
            tokio::task::spawn_blocking(move || ensure_playbook(&project, &session_id, skills_dir))
                .await
                .map_err(|e| anyhow!("playbook task failed: {e}"))??;

        let native_session = match ctx.native_session_id.clone() {
            Some(id) => tokio::task::spawn_blocking(move || native_store::cursor_session(&id))
                .await
                .map_err(|error| anyhow!("Cursor session lookup failed: {error}"))??,
            None => None,
        };
        let native_store = native_session
            .as_ref()
            .map(|session| session.store)
            .unwrap_or(NativeStore::Isolated);
        let cursor_home =
            tokio::task::spawn_blocking(move || native_store::prepare_cursor(native_store))
                .await
                .map_err(|error| anyhow!("Cursor config preparation failed: {error}"))??;

        let resume = ctx
            .native_session_id
            .clone()
            .filter(|_| native_session.is_some());
        let mut prompt = ctx.text.clone();
        if ctx.native_session_id.is_some() && resume.is_none() {
            if let Some(recovery) = super::native_recovery_context(ctx, "Cursor")? {
                prompt = format!("{recovery}\n\n{prompt}");
            }
        }
        if resume.is_none() {
            prompt = first_turn_prompt(&prompt);
        }

        let mut cmd = crate::process::tokio_command(&bin);
        cmd.args([
            "--print",
            "--output-format",
            "stream-json",
            "--stream-partial-output",
            "--trust",
            "--workspace",
        ])
        .arg(&repo);
        if let Some(model) = ctx.model.as_deref().filter(|model| !model.is_empty()) {
            cmd.args(["--model", model]);
        }
        if ctx.plan_mode || ctx.permission_mode == Some(PermissionMode::Plan) {
            cmd.args(["--mode", "plan"]);
        } else {
            match ctx.permission_mode.unwrap_or(PermissionMode::Auto) {
                PermissionMode::Ask => {
                    cmd.args(["--mode", "ask"]);
                }
                PermissionMode::Bypass => {
                    cmd.args(["--force", "--sandbox", "disabled"]);
                }
                PermissionMode::Auto | PermissionMode::AcceptEdits | PermissionMode::Plan => {
                    cmd.arg("--force");
                }
            }
        }
        if let Some(native_id) = &resume {
            cmd.args(["--resume", native_id]);
        }
        let log_name = format!("cursor-{}", uuid::Uuid::new_v4());
        let log_path = crate::data_dir::data_dir().join(format!("agent-{log_name}.log"));
        cmd.current_dir(&repo);
        prepare_env(&mut cmd);
        cmd.env("CURSOR_CONFIG_DIR", &cursor_home);
        if native_store == NativeStore::Isolated {
            cmd.env("CURSOR_DATA_DIR", &cursor_home);
        }
        cmd.env("NO_COLOR", "1");
        set_chat_session_env(&mut cmd, &ctx.session_id, "cursor", ctx.host.up_port())?;

        ctx.persist_delivery(DeliveryState::Unknown)?;
        let mut child = crate::keep::spawn(crate::keep::Keep {
            command: cmd.as_std(),
            io: crate::keep::Io::Pipes {
                stderr: Some(log_path.clone()),
            },
            retain: crate::keep::LOSSLESS,
            owner: crate::keep::Owner::Agent {
                harness: "cursor".into(),
                session_id: ctx.session_id.clone(),
                state: serde_json::json!({"per_turn":true}),
            }
            .to_value(),
        })
        .await
        .inspect_err(|_| {
            ctx.mark_delivery(DeliveryState::NotSent);
        })?;
        let mut stdin = child
            .take_stdin()
            .ok_or_else(|| anyhow!("Cursor keeper has no stdin"))?;
        stdin.write_all(prompt.as_bytes()).await?;
        child.handle().close_stdin();
        let state = TurnState {
            log_path,
            ..Default::default()
        };
        (child, state, 0)
    };
    let keeper = child.handle();
    let mut lines = child
        .take_stdout()
        .ok_or_else(|| anyhow!("Cursor keeper has no stdout"))?
        .lines();
    lines.skip_to(offset)?;
    ctx.flush_at(&keeper, offset, &state)?;

    loop {
        let next = tokio::select! {
            biased;
            next = tokio::time::timeout(TURN_WATCHDOG, lines.next_line()) => next,
            _ = keeper.wait() => break,
            _ = ctx.flush_due() => {
                ctx.flush_at(&keeper, offset, &state)?;
                continue;
            }
        };
        match next {
            Ok(Ok(Some((line, end)))) => {
                offset = end;
                let Ok(event) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                ctx.mark_delivery(DeliveryState::Accepted);
                let terminal = apply_event(ctx, &mut state, &event);
                if let Some(sid) = state.native_session_id.as_deref() {
                    ctx.set_native_session_id(sid);
                }
                ctx.maybe_flush_at(&keeper, offset, &state);
                if terminal {
                    break;
                }
            }
            Ok(Ok(None)) => break,
            Ok(Err(error)) => {
                return Err(anyhow!("cursor stdout: {error}"));
            }
            Err(_) => {
                return Err(anyhow!(
                    "Cursor Agent went silent for {} minutes and was interrupted.",
                    TURN_WATCHDOG.as_secs() / 60
                ));
            }
        }
    }

    let status = keeper.wait().await;
    let log_path = &state.log_path;
    if !state.saw_result {
        return Err(anyhow!("{}", cursor_exit_detail(&status, log_path)));
    }
    if ctx.plan_mode {
        if let Some(card) = plan_card(&ctx.assistant.parts, &ctx.assistant.id, state.turn_errored) {
            ctx.upsert_part(card);
        }
    }
    if state.turn_errored {
        let message = ctx
            .assistant
            .parts
            .iter()
            .rev()
            .find_map(|part| part.state.as_ref()?.error.clone())
            .unwrap_or_else(|| "Cursor reported a terminal turn error".into());
        ctx.mark_terminal_failure("cursor_terminal", message);
    } else if status.code == Some(0) {
        let _ = std::fs::remove_file(log_path);
    }
    ctx.flush_at(&keeper, offset, &state)?;
    Ok(())
}

fn apply_event(ctx: &mut TurnCtx, state: &mut TurnState, event: &Value) -> bool {
    if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
        state.native_session_id = Some(sid.to_string());
    }
    let kind = event.get("type").and_then(Value::as_str);
    if !state.executed && matches!(kind, Some("assistant" | "thinking" | "tool_call")) {
        state.executed = true;
        ctx.record_native_usage(
            &format!("cursor-result-{}", ctx.attempt_count_for_usage()),
            state.init_model.as_deref(),
            None,
            orx_system::usage::TokenUsage::default(),
            None,
        );
    }
    match kind {
        Some("system") if event.get("subtype").and_then(Value::as_str) == Some("init") => {
            state.init_model = event
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_string);
            false
        }
        Some("thinking") => {
            if event.get("subtype").and_then(Value::as_str) == Some("delta") {
                if let Some(text) = event.get("text").and_then(Value::as_str) {
                    let id = match &state.reasoning_part_id {
                        Some(id) => id.clone(),
                        None => {
                            close_text_segment(state);
                            let id = next_text_id(state);
                            ctx.upsert_part(WirePart::reasoning(id.clone(), ""));
                            state.reasoning_part_id = Some(id.clone());
                            id
                        }
                    };
                    ctx.append_part_text(&id, text);
                }
            } else {
                state.reasoning_part_id = None;
            }
            false
        }
        Some("assistant") => {
            state.reasoning_part_id = None;
            apply_assistant(ctx, state, event);
            false
        }
        Some("tool_call") => {
            apply_tool_call(ctx, state, event);
            false
        }
        Some("retry") => {
            if let (Some(id), Some(len)) = (&state.text_part_id, state.text_len_before_delta) {
                if let Some(text) = ctx
                    .assistant
                    .parts
                    .iter()
                    .find(|part| &part.id == id)
                    .and_then(|part| part.text.as_deref())
                {
                    ctx.upsert_part(WirePart::text(id.clone(), &text[..len]));
                }
            }
            close_text_segment(state);
            false
        }
        Some("result") => {
            state.saw_result = true;
            let is_error = event
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || event.get("subtype").and_then(Value::as_str) == Some("error");
            if let Some(usage) = result_usage(event, is_error) {
                ctx.record_native_usage(
                    &format!("cursor-result-{}", ctx.attempt_count_for_usage()),
                    state.init_model.as_deref(),
                    None,
                    usage,
                    None,
                );
            }
            if is_error {
                state.turn_errored = true;
                let detail = event
                    .get("result")
                    .and_then(Value::as_str)
                    .or_else(|| event.get("error").and_then(Value::as_str))
                    .unwrap_or("Cursor reported an error")
                    .to_string();
                ctx.push_error(detail);
            } else {
                ctx.mark_final_text_tail();
            }
            true
        }
        _ => false,
    }
}

fn apply_assistant(ctx: &mut TurnCtx, state: &mut TurnState, event: &Value) {
    let text = assistant_text(event);
    if text.is_empty() {
        return;
    }
    // `--stream-partial-output` emits three assistant shapes. Only the delta
    // (timestamp, no model_call_id) is new text; the others duplicate it.
    let has_ts = event.get("timestamp_ms").is_some();
    let has_mc = event.get("model_call_id").is_some();
    if has_mc || (!has_ts && state.streamed_current) {
        if !has_ts {
            close_text_segment(state);
        }
        return;
    }
    if has_ts {
        state.streamed_current = true;
        let id = match state.text_part_id.as_ref() {
            Some(id) => id.clone(),
            None => {
                let id = next_text_id(state);
                state.text_part_id = Some(id.clone());
                id
            }
        };
        if ctx.assistant.parts.iter().all(|part| part.id != id) {
            ctx.upsert_part(WirePart::text(id.clone(), ""));
        }
        state.text_len_before_delta = ctx
            .assistant
            .parts
            .iter()
            .find(|part| part.id == id)
            .and_then(|part| part.text.as_ref())
            .map(String::len);
        ctx.append_part_text(&id, &text);
    } else {
        let id = state
            .text_part_id
            .take()
            .unwrap_or_else(|| next_text_id(state));
        ctx.upsert_part(WirePart::text(id, &text));
        close_text_segment(state);
    }
}

fn apply_tool_call(ctx: &mut TurnCtx, state: &mut TurnState, event: &Value) {
    state.reasoning_part_id = None;
    close_text_segment(state);
    let subtype = event.get("subtype").and_then(Value::as_str).unwrap_or("");
    let call_id = event
        .get("call_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("tool-{}", state.text_seq));
    let (name, args, result) = tool_call_parts(event.get("tool_call").unwrap_or(&Value::Null));
    match subtype {
        "started" => {
            ctx.upsert_part(WirePart {
                id: call_id,
                kind: "tool".into(),
                text: None,
                tool: Some(name),
                state: Some(WireToolState {
                    status: "running".into(),
                    input: args,
                    output: None,
                    error: None,
                    title: None,
                }),
                prompt: None,
                phase: None,
                children: Vec::new(),
                orx: None,
            });
        }
        "completed" => {
            let (ok, output) = result
                .as_ref()
                .map(tool_result_text)
                .unwrap_or((true, String::new()));
            if let Some(part) = find_part_mut(&mut ctx.assistant.parts, &call_id) {
                if let Some(part_state) = part.state.as_mut() {
                    part_state.status = if ok { "completed" } else { "error" }.into();
                    if ok {
                        part_state.output = Some(output);
                    } else {
                        part_state.error = Some(output);
                    }
                }
            } else {
                ctx.upsert_part(WirePart {
                    id: call_id,
                    kind: "tool".into(),
                    text: None,
                    tool: Some(name),
                    state: Some(WireToolState {
                        status: if ok { "completed" } else { "error" }.into(),
                        input: args,
                        output: ok.then_some(output.clone()),
                        error: (!ok).then_some(output),
                        title: None,
                    }),
                    prompt: None,
                    phase: None,
                    children: Vec::new(),
                    orx: None,
                });
            }
        }
        _ => {}
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct TurnState {
    log_path: PathBuf,
    init_model: Option<String>,
    executed: bool,
    native_session_id: Option<String>,
    text_part_id: Option<String>,
    reasoning_part_id: Option<String>,
    streamed_current: bool,
    text_seq: usize,
    text_len_before_delta: Option<usize>,
    turn_errored: bool,
    saw_result: bool,
}

pub fn next_text_id(state: &mut TurnState) -> String {
    state.text_seq += 1;
    format!("text-{}", state.text_seq)
}

pub fn close_text_segment(state: &mut TurnState) {
    state.text_part_id = None;
    state.streamed_current = false;
    state.text_len_before_delta = None;
}
