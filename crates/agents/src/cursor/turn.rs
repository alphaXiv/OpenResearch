use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncWriteExt;

use super::cards::plan_card;
use super::config::find_cursor;
use super::events::apply_event;
use super::one_shot::cursor_cli_error;
use super::Cursor;
use crate::api::{
    DeliveryState, MessagePhase, TokenCounts, TurnInput, TurnSink, UsageSample, WirePart,
};
use crate::native_store::{self, NativeStore};
use crate::opencode::host::PLAYBOOK_REL;
use crate::options::PermissionMode;
use crate::prepare_env;
use crate::{Harness, TURN_WATCHDOG};
use remote::keep::KeptHandle;
use system::error::{anyhow, Result};

fn read_log_tail(path: &Path, max: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};

    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(len.saturating_sub(max as u64)));
    let mut data = Vec::new();
    let _ = file.take(max as u64).read_to_end(&mut data);
    String::from_utf8_lossy(&data).into_owned()
}

fn cursor_exit_detail(status: impl std::fmt::Debug, log: &Path) -> String {
    let tail = read_log_tail(log, 8 * 1024);
    cursor_cli_error(&tail).unwrap_or_else(|| {
        format!(
            "Cursor ended without a result ({status:?}); see {}",
            log.display()
        )
    })
}

fn first_turn_prompt(text: &str) -> String {
    format!(
        "Read and follow `{PLAYBOOK_REL}` before acting. It is the OpenResearch session playbook for this worktree.\n\n{text}"
    )
}

pub(super) struct Turn<'a> {
    pub(super) input: TurnInput,
    pub(super) sink: &'a mut dyn TurnSink,
}

impl std::ops::Deref for Turn<'_> {
    type Target = TurnInput;

    fn deref(&self) -> &TurnInput {
        &self.input
    }
}

impl Turn<'_> {
    pub(super) fn parts(&mut self) -> &mut Vec<WirePart> {
        self.sink.parts()
    }

    fn flush_at(&mut self, keeper: &KeptHandle, offset: u64, state: &TurnState) -> Result<()> {
        let state = serde_json::to_value(state)?;
        self.sink.checkpoint(keeper, offset, &state)
    }

    fn maybe_flush_at(&mut self, keeper: &KeptHandle, offset: u64, state: &TurnState) {
        match serde_json::to_value(state) {
            Ok(state) => self.sink.maybe_checkpoint(keeper, offset, &state),
            Err(error) => eprintln!("orx up: could not save turn {}: {error:#}", self.turn_id),
        }
    }

    pub(super) fn upsert_part(&mut self, part: WirePart) {
        self.sink.upsert(part);
    }

    pub(super) fn append_part_text(&mut self, part_id: &str, delta: &str) {
        self.sink.append(part_id, delta);
    }

    fn set_native_session_id(&mut self, native_id: &str) {
        self.input.native_session_id = Some(native_id.to_string());
        self.sink.native_session(Some(native_id));
    }

    pub(super) fn record_usage(&mut self, model: Option<&str>, tokens: TokenCounts) {
        let id = format!("cursor-result-{}", self.sink.usage_attempt());
        self.sink.usage_sample(UsageSample {
            id,
            model: model.map(str::to_string),
            provider: None,
            tokens,
            cost_usd: None,
        });
    }

    pub(super) fn mark_final_text_tail(&mut self) {
        let parts = self.parts();
        let tail = parts
            .iter()
            .rev()
            .take_while(|part| matches!(part.kind.as_str(), "text" | "reasoning"))
            .count();
        let start = parts.len() - tail;
        for (index, part) in parts.iter_mut().enumerate() {
            if part.kind == "text" {
                part.phase = Some(if index >= start {
                    MessagePhase::FinalAnswer
                } else {
                    MessagePhase::Commentary
                });
            }
        }
    }
}

pub(super) async fn run_turn(ctx: &mut Turn<'_>) -> Result<()> {
    let (mut child, mut state, mut offset) = if let Some(resume) = &ctx.resume {
        (
            remote::keep::attach(&resume.keep_id).await?,
            serde_json::from_value::<TurnState>(resume.state.clone())?,
            resume.offset,
        )
    } else {
        let bin = find_cursor().ok_or_else(|| {
            anyhow!(
                "cursor-agent not found on PATH — install Cursor CLI and run `agent login` first"
            )
        })?;
        let (repo, _playbook) = ctx
            .events
            .playbook_file(Cursor.session_skills_dir())
            .await?;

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
            if let Some(recovery) = ctx.sink.recovery_context("Cursor")? {
                prompt = format!("{recovery}\n\n{prompt}");
            }
        }
        if resume.is_none() {
            prompt = first_turn_prompt(&prompt);
        }

        let mut cmd = system::process::tokio_command(&bin);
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
        let log_path = system::data_dir::data_dir().join(format!("agent-{log_name}.log"));
        cmd.current_dir(&repo);
        prepare_env(&mut cmd);
        cmd.env("CURSOR_CONFIG_DIR", &cursor_home);
        if native_store == NativeStore::Isolated {
            cmd.env("CURSOR_DATA_DIR", &cursor_home);
        }
        cmd.env("NO_COLOR", "1");
        ctx.events.prepare_command(&mut cmd)?;

        ctx.sink.persist_delivery(DeliveryState::Unknown)?;
        let mut child = remote::keep::spawn(remote::keep::Keep {
            command: cmd.as_std(),
            io: remote::keep::Io::Pipes {
                stderr: Some(log_path.clone()),
            },
            retain: remote::keep::LOSSLESS,
            owner: remote::keep::Owner::Agent {
                harness: "cursor".into(),
                session_id: ctx.session_id.clone(),
                state: serde_json::json!({"per_turn":true}),
            }
            .to_value(),
        })
        .await
        .inspect_err(|_| {
            ctx.sink.mark_delivery(DeliveryState::NotSent);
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
            _ = ctx.sink.flush_due() => {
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
                ctx.sink.mark_delivery(DeliveryState::Accepted);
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
        let id = ctx.sink.message_id().to_string();
        if let Some(card) = plan_card(ctx.parts(), &id, state.turn_errored) {
            ctx.upsert_part(card);
        }
    }
    if state.turn_errored {
        let message = ctx
            .parts()
            .iter()
            .rev()
            .find_map(|part| part.state.as_ref()?.error.clone())
            .unwrap_or_else(|| "Cursor reported a terminal turn error".into());
        ctx.sink.fail("cursor_terminal", message);
    } else if status.code == Some(0) {
        let _ = std::fs::remove_file(log_path);
    }
    ctx.flush_at(&keeper, offset, &state)?;
    Ok(())
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct TurnState {
    log_path: PathBuf,
    pub(super) init_model: Option<String>,
    pub(super) executed: bool,
    pub(super) native_session_id: Option<String>,
    pub(super) text_part_id: Option<String>,
    pub(super) reasoning_part_id: Option<String>,
    pub(super) streamed_current: bool,
    pub(super) text_seq: usize,
    pub(super) text_len_before_delta: Option<usize>,
    pub(super) turn_errored: bool,
    pub(super) saw_result: bool,
}
