use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::spec::{approvals_path, copies, find_agy, launch, log_path, stop_error_path};
use crate::acp::driver::{
    open_session, orx_mcp_servers, prompt_session, resumed_session, Dialect, Driver, NativeTools,
    Turn,
};
use crate::acp::process::host::{host, Client, Event};
use crate::acp::spec::{Definition, SESSION_SKILLS_DIR};
use crate::contract::{
    Adoption, CompactOutcome, ResumeAction, TurnFailure, TurnOutcome, TurnResult,
};
use crate::contract::{
    CompactInput, SessionEvents, SessionRef, TokenCounts, TurnInput, TurnSink, UsageSample,
};
use crate::options::{PermissionMode, REASONING_DEFAULT_ID};
use crate::transcript::{PromptAnswer, WirePart, WirePrompt, WireQuestionOption};
use system::error::{anyhow, Context, Result};

const COMPACT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const STOP_HOOK_TIMEOUT_SECS: u64 = 3600;

static DIALECT: Dialect = Dialect {
    native_tools: Some(NativeTools {
        tool: normalize_tool,
        questions,
    }),
    tool_output: without_hook_notice,
};

fn read_stop_error(session_id: &str, conversation: &str) -> Option<String> {
    let path = stop_error_path(session_id);
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    (saved["conversationId"] == conversation)
        .then(|| saved["error"].as_str().map(str::to_owned))
        .flatten()
}

fn write_hooks(repo: &Path) -> Result<()> {
    std::fs::create_dir_all(repo)?;
    let tracked = system::git::command()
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
    let exe = system::paths::spawnable_exe()?;
    #[cfg(not(windows))]
    let command = format!(
        "{} antigravity-gate",
        remote::ssh::sh_quote(&exe.to_string_lossy())
    );
    #[cfg(windows)]
    let command = {
        anyhow::ensure!(
            exe.file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("orx.exe")),
            "Antigravity's OpenResearch hooks require the executable name orx.exe"
        );
        "orx antigravity-gate".to_string()
    };
    object.remove("openresearch-approval");
    object.insert(
        "openresearch-invocation".into(),
        json!({
            // The stamp is a POSIX shell export.
            "enabled": !cfg!(windows),
            "PreToolUse": [{"matcher": "run_command", "hooks": [{"type": "command", "command": command, "timeout": 60}]}]
        }),
    );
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
    let (repo, _playbook) = events.playbook(Some(SESSION_SKILLS_DIR)).await?;
    write_hooks(&repo)?;
    Ok((definition, repo))
}

pub(super) async fn run(input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
    let session_id = input.session_id.clone();
    let steering = sink.take_steering();
    let mut ctx = Turn {
        spec: &super::spec::SPEC,
        input,
        sink,
        steering,
        harness: Driver {
            dialect: &DIALECT,
            copies,
        },
    };
    let mut prompted = false;
    match run_turn(&mut ctx, &mut prompted).await {
        Ok(()) => Ok(TurnOutcome::Completed),
        Err(error) => {
            host().stop(&session_id).await;
            if !prompted && !remote::keep::handing_off() {
                ctx.sink.release_steers();
            }
            Err(TurnFailure::adapter(error, ctx.sink.delivery()))
        }
    }
}

pub(super) async fn answer(
    session: &SessionRef,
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
        host().answer(&session.session_id, id, &selected).await?;
        return Ok(ResumeAction::Handled { plan_mode: None });
    }
    if prompt.kind == "question" {
        if answer.approve {
            let (text, shown) = answer.as_written(answer.async_question_text(prompt)?);
            session.events.steer(text, shown).await?;
        }
        return Ok(ResumeAction::Handled { plan_mode: None });
    }
    if prompt.kind != "plan" {
        return Ok(ResumeAction::Nothing);
    }
    if crate::shared::plan_rejected_without_note(answer) {
        return Ok(ResumeAction::Nothing);
    }
    Ok(ResumeAction::SendMessage {
        text: crate::shared::synthesize_resume("plan", answer).0,
        mode: None,
        plan_mode: Some(!answer.approve),
    })
}

pub(super) async fn adopt(adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
    let log = log_path(&adoption.session_id);
    host().adopt(adoption, events, Some(&log), copies).await
}

async fn run_turn(ctx: &mut Turn<'_>, prompted: &mut bool) -> Result<()> {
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
        resumed_session(ctx).await?
    } else {
        let (definition, repo) = prepare(
            ctx.events.as_ref(),
            &ctx.session_id,
            ctx.permission_mode,
            ctx.plan_mode,
        )
        .await?;
        open_session(ctx, &definition, &repo, false, Some(log)).await?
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
    let results = prompt_session(ctx, &session).await?;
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
    input: CompactInput,
    events: Arc<dyn SessionEvents>,
) -> Result<CompactOutcome> {
    let native_id = input
        .native_session_id
        .clone()
        .ok_or_else(|| anyhow!("This Antigravity chat has no saved conversation to compact"))?;
    let result = compact_native(&input, events, &native_id).await;
    if result.is_err() {
        host().stop(&input.session_id).await;
    }
    result.map(|()| CompactOutcome::Native)
}

async fn compact_native(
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
    let log = log_path(&ctx.session_id);
    let host = host();
    let mut client = host
        .get(
            &ctx.session_id,
            &definition,
            &repo,
            &events,
            Some(&log),
            copies,
        )
        .await?;
    if client.native_id().is_some_and(|id| id != native_id) {
        host.stop(&ctx.session_id).await;
        client = host
            .get(
                &ctx.session_id,
                &definition,
                &repo,
                &events,
                Some(&log),
                copies,
            )
            .await?;
    }
    if client.native_id().is_none() {
        client
            .restore(native_id, &repo, orx_mcp_servers(&ctx.tools)?)
            .await
            .map_err(|error| {
                anyhow!("Antigravity could not reopen this conversation to compact it: {error}")
            })?;
    }
    struct Idle<'a>(&'a Client);
    impl Drop for Idle<'_> {
        fn drop(&mut self) {
            self.0.end_turn();
        }
    }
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

fn permission_choice(prompt: &WirePrompt, approve: bool) -> Option<String> {
    let kind = if approve { "allow_once" } else { "reject_once" };
    prompt
        .native_choices
        .iter()
        .find(|choice| choice.kind == kind)
        .map(|choice| choice.id.clone())
}

fn questions(
    ctx: &mut Turn<'_>,
    tool: &str,
    tool_id: &str,
    tool_part: &str,
    input: Option<&Value>,
) -> Option<Vec<WirePart>> {
    if tool != "ask_question" {
        return Some(Vec::new());
    }
    if question_shown_before(ctx, tool_part) {
        return None;
    }
    Some(question_parts(tool_id, input, ctx.sink.parts()))
}

fn question_shown_before(ctx: &mut Turn<'_>, tool_part: &str) -> bool {
    if ctx.sink.parts().iter().any(|part| part.id == tool_part) {
        return false;
    }
    ctx.events.saved_parts().map_or_else(
        |error| {
            eprintln!(
                "orx up: could not check whether Antigravity question {tool_part} was already shown: {error:#}"
            );
            true
        },
        |saved| saved.iter().any(|part| part.id == tool_part),
    )
}

fn question_parts(tool_id: &str, input: Option<&Value>, prior: &[WirePart]) -> Vec<WirePart> {
    input
        .and_then(|input| input["questions"].as_array())
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, question)| {
            let text = question["question"].as_str()?;
            let id = format!("acp-question-{tool_id}-{index}");
            let prompt = prior
                .iter()
                .find(|part| part.id == id)
                .and_then(|part| part.prompt.clone())
                .unwrap_or_else(|| WirePrompt {
                    kind: "question".into(),
                    question: Some(text.to_owned()),
                    options: question["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(|label| WireQuestionOption {
                            label: match label.strip_prefix("(Recommended)") {
                                Some(rest) => format!("{} (Recommended)", rest.trim_start()),
                                None => label.to_owned(),
                            },
                            description: None,
                        })
                        .collect(),
                    multi_select: question["is_multi_select"].as_bool().unwrap_or(false),
                    ..Default::default()
                });
            Some(WirePart::prompt(id, prompt))
        })
        .collect()
}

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
            if !crate::shared::should_synthesize_plan(true, false, false, last_text) {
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

fn drop_question_fallback(ctx: &mut Turn<'_>) {
    let parts: &[WirePart] = ctx.sink.parts();
    let asks =
        |part: &WirePart| part.kind == "tool" && part.tool.as_deref() == Some("AskUserQuestion");
    let Some(first) = parts.iter().position(asks) else {
        return;
    };
    let after = &parts[first..];
    let asked: Vec<&Value> = after
        .iter()
        .filter(|part| asks(part))
        .filter_map(|part| part.state.as_ref()?.input.as_ref()?["questions"].as_array())
        .flatten()
        .collect();
    let is_fallback_line = |line: &str| {
        let line = line.trim();
        let option = line
            .strip_prefix("- [")
            .and_then(|rest| rest.split_once("] "))
            .filter(|(number, _)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
            .map(|(_, option)| option);
        line.is_empty()
            || asked.iter().any(|question| {
                question["question"].as_str() == Some(line)
                    || option.is_some_and(|option| {
                        question["options"].as_array().is_some_and(|options| {
                            options.iter().any(|item| item.as_str() == Some(option))
                        })
                    })
            })
    };
    let edits = after
        .iter()
        .filter(|part| part.kind == "text")
        .filter_map(|part| {
            let text = part.text.as_deref()?;
            let kept = text
                .lines()
                .skip_while(|line| is_fallback_line(line))
                .collect::<Vec<_>>()
                .join("\n");
            (kept.trim() != text.trim()).then(|| (part.id.clone(), kept.trim().to_string()))
        })
        .collect();
    apply_text_edits(ctx, edits);
}

const ERROR_MARKER: &str = "Agent execution terminated due to error.";
const RETRY_NOTICE: &str = "Model produced invalid output.";
const HOOK_NOTICE: &str = "A pre-tool hook changed the arguments of this tool call before it ran.";

fn take_notices(ctx: &mut Turn<'_>) -> bool {
    let last_text = ctx
        .sink
        .parts()
        .iter()
        .rposition(|part| part.kind == "text");
    let is_notice = |line: &str, notice: &str| {
        let line = line.trim();
        line.strip_prefix('⚠').map_or(line, str::trim_start) == notice
    };

    let mut gave_up = false;
    let mut edits = Vec::new();
    for (index, part) in ctx.sink.parts().iter().enumerate() {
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
    apply_text_edits(ctx, edits);
    gave_up
}

pub fn without_hook_notice(output: &str) -> String {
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

pub fn normalize_tool<'a>(name: &'a str, params: Option<&Value>) -> (Cow<'a, str>, Option<Value>) {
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
        "ask_question" => ("AskUserQuestion", &[]),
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

fn apply_text_edits(ctx: &mut Turn<'_>, edits: Vec<(String, String)>) {
    for (id, kept) in edits {
        if kept.is_empty() {
            ctx.sink.parts().retain(|part| part.id != id);
        } else {
            ctx.sink.upsert(WirePart::text(&id, kept));
        }
    }
}

fn turn_model(events: &dyn SessionEvents, started: i64) -> Option<String> {
    let models = events
        .invocation_models(started)
        .inspect_err(|error| {
            eprintln!("orx up: could not read Antigravity's invocation models: {error}")
        })
        .ok()?;
    match models.as_slice() {
        [model] => {
            Some(crate::models::names::without_variant(&super::spec::SPEC.caps, model).to_string())
        }
        _ => None,
    }
}

fn turn_usage(result: &Value) -> Option<system::usage::TokenUsage> {
    let usage = &result["usage"];
    let cache_read = usage["cachedReadTokens"].as_u64();
    let cache_write = usage["cachedWriteTokens"].as_u64();
    let tokens = system::usage::TokenUsage {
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

pub fn invocation_sample_id(conversation: &str, step: i64) -> String {
    format!("antigravity:{conversation}:step:{step}")
}
