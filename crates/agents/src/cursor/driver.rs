mod cards;
mod events;
mod state;
mod usage;

use std::path::Path;

use serde_json::Value;
use tokio::io::AsyncWriteExt;

use super::process::cursor_cli_error;
use super::spec::{find_cursor, SESSION_SKILLS_DIR};
use crate::contract::{DeliveryState, TurnInput, TurnSink};
use crate::contract::{ResumeAction, TurnFailure, TurnOutcome, TurnResult};
use crate::native_store::NativeStore;
use crate::options::PermissionMode;
use crate::shared::prepare_env;
use crate::shared::Turn;
use crate::shared::PLAYBOOK_REL;
use crate::shared::TURN_WATCHDOG;
use crate::transcript::{PromptAnswer, WirePrompt};
use cards::plan_card;
use events::apply_event;
use state::TurnState;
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

pub(super) async fn run(input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
    let mut ctx = Turn {
        spec: &super::spec::SPEC,
        input,
        sink,
        steering: None,
        harness: (),
    };
    run_turn(&mut ctx)
        .await
        .map(|()| TurnOutcome::Completed)
        .map_err(|error| TurnFailure::adapter(error, ctx.sink.delivery()))
}

pub(super) fn answer(prompt: &WirePrompt, answer: &PromptAnswer) -> ResumeAction {
    if prompt.kind != "plan" {
        return ResumeAction::Nothing;
    }
    crate::shared::plan_answer(answer)
}

async fn run_turn(ctx: &mut Turn<'_>) -> Result<()> {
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
        let (repo, _playbook) = ctx.events.playbook_file(Some(SESSION_SKILLS_DIR)).await?;

        let native_session = match ctx.native_session_id.clone() {
            Some(id) => tokio::task::spawn_blocking(move || super::process::cursor_session(&id))
                .await
                .map_err(|error| anyhow!("Cursor session lookup failed: {error}"))??,
            None => None,
        };
        let native_store = native_session
            .as_ref()
            .map(|session| session.store)
            .unwrap_or(NativeStore::Isolated);
        let cursor_home =
            tokio::task::spawn_blocking(move || super::process::prepare_cursor(native_store))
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
        if let Some(card) = plan_card(ctx.sink.parts(), &id, state.turn_errored) {
            ctx.sink.upsert(card);
        }
    }
    if state.turn_errored {
        let message = ctx
            .sink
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
