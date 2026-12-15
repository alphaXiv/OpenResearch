use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::cards::plan_card;
use super::config::find_agy;
use super::events::{drop_question_fallback, take_notices, ERROR_MARKER};
use super::hooks::{approvals_path, read_stop_error, stop_error_path, write_hooks};
use super::usage::{turn_model, turn_usage};
use super::SPEC;
use crate::acp::runtime::{
    host::{host, Event},
    Definition,
};
use crate::acp::Turn;
use crate::api::{CompactInput, SessionEvents, TokenCounts, UsageSample};
use crate::options::{PermissionMode, REASONING_DEFAULT_ID};
use system::error::{anyhow, Context, Result};

const COMPACT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub fn log_path(session_id: &str) -> PathBuf {
    system::data_dir::data_dir().join(format!("agent-antigravity-{session_id}.log"))
}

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
        name: SPEC.name.to_string(),
        executable: bin.to_string_lossy().into_owned(),
        arguments,
        unknown: Default::default(),
    }
}

async fn prepare(
    events: &dyn SessionEvents,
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
    let (repo, _playbook) = events
        .playbook(Some(crate::acp::SESSION_SKILLS_DIR))
        .await?;
    write_hooks(&repo)?;
    Ok((definition, repo))
}

pub(super) async fn run_turn(ctx: &mut Turn<'_>, prompted: &mut bool) -> Result<()> {
    let log = log_path(&ctx.session_id);
    if host().connected(&ctx.session_id).await.is_err() {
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

async fn turn(ctx: &mut Turn<'_>, log: &Path, logged: u64, prompted: &mut bool) -> Result<()> {
    let resuming = ctx.resume.is_some();
    let session = if resuming {
        crate::acp::resumed_session(ctx).await?
    } else {
        let (definition, repo) = prepare(
            ctx.events.as_ref(),
            &ctx.session_id,
            ctx.permission_mode,
            ctx.plan_mode,
        )
        .await?;
        crate::acp::open_session(ctx, &definition, &repo, false).await?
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
        ctx.sink.started_at()
    } else {
        system::now_ms()
    };
    *prompted = true;
    let results = crate::acp::prompt_session(ctx, &session).await?;
    let mut model = None;
    for (index, result) in results.iter().enumerate() {
        if let Some(usage) = turn_usage(result) {
            let model = model.get_or_insert_with(|| turn_model(ctx.events.as_ref(), started));
            let sample = if index == 0 {
                format!("antigravity-acp-{}", ctx.sink.usage_attempt())
            } else {
                format!("antigravity-acp-{}-steer-{index}", ctx.sink.usage_attempt())
            };
            ctx.sink.usage_sample(UsageSample {
                id: sample,
                model: model.clone(),
                provider: None,
                tokens: TokenCounts {
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    cache_read_tokens: usage.cache_read_tokens,
                    cache_write_tokens: usage.cache_write_tokens,
                    reasoning_tokens: usage.reasoning_tokens,
                },
                cost_usd: None,
            });
        }
    }
    drop_question_fallback(ctx);
    if take_notices(ctx) {
        let cause = read_stop_error(&ctx.session_id, &native_id)
            .or_else(|| logged_network_failure(log, logged));
        let message = match cause {
            Some(cause) => format!("Antigravity stopped with an error: {cause}"),
            None => format!("Antigravity stopped with an error; see {}", log.display()),
        };
        ctx.sink.fail("antigravity_terminal", message);
        return Ok(());
    }
    if ctx.plan_mode {
        let message_id = ctx.sink.message_id().to_string();
        if let Some(card) = plan_card(ctx.sink.parts(), &message_id) {
            ctx.sink.upsert(card);
        }
    }
    Ok(())
}

fn logged_network_failure(log: &Path, offset: u64) -> Option<String> {
    use std::io::{Read as _, Seek as _};
    let mut file = std::fs::File::open(log).ok()?;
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

const NETWORK_FAILURES: &[&str] = &[
    "dial tcp",
    "connection refused",
    "no such host",
    "network is unreachable",
    "i/o timeout",
    "TLS handshake timeout",
];

fn logged_error(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('E').or_else(|| line.strip_prefix('F'))?;
    if !rest.get(..4)?.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (_, message) = rest.split_once("] ")?;
    (!message.trim().is_empty()).then_some(message)
}

pub(super) async fn compact(
    ctx: &CompactInput,
    events: Arc<dyn SessionEvents>,
    native_id: &str,
) -> Result<()> {
    let (definition, repo) = prepare(
        events.as_ref(),
        &ctx.session_id,
        ctx.permission_mode,
        ctx.plan_mode,
    )
    .await?;
    let host = host();
    let mut client = host
        .get(&ctx.session_id, &definition, &repo, &events)
        .await?;
    if client.native_id().is_some_and(|id| id != native_id) {
        host.stop(&ctx.session_id).await;
        client = host
            .get(&ctx.session_id, &definition, &repo, &events)
            .await?;
    }
    if client.native_id().is_none() {
        client
            .restore(native_id, &repo, crate::acp::orx_mcp_servers(&ctx.tools)?)
            .await
            .map_err(|error| {
                anyhow!("Antigravity could not reopen this conversation to compact it: {error}")
            })?;
    }
    struct Idle<'a>(&'a crate::acp::runtime::host::Client);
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
