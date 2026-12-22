use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use super::acp::Turn;
use super::detect::{resolve_symlinks, HarnessAuthState, HarnessInfo, ModelInfo};
use super::options::{
    HarnessOptions, OptionChoice, PermissionMode, PlanActivation, REASONING_DEFAULT_ID,
};
use super::prepare_env;
use super::{
    Adoption, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction, TurnFailure,
    TurnOutcome, TurnResult,
};
use crate::acp::runtime::{
    host::{host, Event},
    Definition,
};
use crate::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome,
    PromptAnswer, SessionEvents, SessionRef, TokenCounts, TurnInput, TurnSink, UsageSample,
    WirePart, WirePrompt, WireQuestionOption,
};
use crate::usage::{PlanWindow, Read, Snapshot, Unanswered};
use system::error::{anyhow, Context, Result};
use system::shell_env::installs;

const ERROR_MARKER: &str = "Agent execution terminated due to error.";
const RETRY_NOTICE: &str = "Model produced invalid output.";
const HOOK_NOTICE: &str = "A pre-tool hook changed the arguments of this tool call before it ran.";
const STOP_HOOK_TIMEOUT_SECS: u64 = 3600;

const AGY_REINSTALL: &str =
    "Reinstall Antigravity CLI via curl -fsSL https://antigravity.google/cli/install.sh | bash";
const CLI_QUERY_TIMEOUT: Duration = Duration::from_secs(15);
const COMPACT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const TEXT_ONLY_AGENT: &str = "orx-text-only";

pub struct Antigravity;

static SPEC: AgentSpec = AgentSpec {
    id: Cow::Borrowed("antigravity"),
    name: Cow::Borrowed("Google Antigravity"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        requires_model: false,
        forks_at_message: false,
        fresh_branches: false,
    },
};

#[async_trait]
impl Agent for Antigravity {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        let snapshot = input.snapshot;
        let mut info = HarnessInfo::new(SPEC.id.as_ref(), SPEC.name.as_ref());
        super::detect::record_selected(
            &mut info,
            snapshot,
            "antigravity",
            find_agy,
            find_agy_working(),
        )
        .await;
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
                        info.configured_model = system::config::home_dir()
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
                        info.auth_state = if is_signed_out_message(&message) {
                            HarnessAuthState::NeedsLogin
                        } else {
                            HarnessAuthState::Unknown
                        };
                        info.models_failed = true;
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

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let session_id = input.session_id.clone();
        let steering = sink.take_steering();
        let mut ctx = Turn {
            input,
            sink,
            steering,
            antigravity: true,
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

    async fn answer(
        &self,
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
        if !answer.approve && answer.note.as_deref().is_none_or(|s| s.trim().is_empty()) {
            return Ok(ResumeAction::Nothing);
        }
        Ok(ResumeAction::SendMessage {
            text: super::synthesize_resume("plan", answer).0,
            mode: None,
            plan_mode: Some(!answer.approve),
        })
    }

    async fn interrupt(
        &self,
        session_id: &str,
        _native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome {
        host().stop_and_settle_steers(session_id, steers).await
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        let native_id = input
            .native_session_id
            .clone()
            .ok_or_else(|| anyhow!("This Antigravity chat has no saved conversation to compact"))?;
        let result = compact(&input, events, &native_id).await;
        if result.is_err() {
            host().stop(&input.session_id).await;
        }
        result.map(|()| CompactOutcome::Native)
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        use tokio::io::AsyncWriteExt;
        if tools || request.profile.is_some() {
            return Err(anyhow!(
                "Antigravity background requests require the default account and no tools."
            ));
        }
        let model = request
            .model
            .filter(|id| valid_model(id))
            .ok_or_else(|| anyhow!("Choose an available Antigravity model in Settings."))?;
        let bin =
            find_agy().ok_or_else(|| anyhow!("Install Antigravity CLI and sign in with agy."))?;
        let dir = tempfile::Builder::new()
            .prefix("orx-agy-")
            .tempdir()
            .context("Creating an empty workspace for Antigravity")?;
        let workspace_config = dir.path().join(".agents");
        let agent_dir = workspace_config.join("agents");
        std::fs::create_dir_all(&agent_dir).context("Creating Antigravity agent directory")?;
        std::fs::write(
            agent_dir.join(format!("{TEXT_ONLY_AGENT}.md")),
            format!(
                "---
name: {TEXT_ONLY_AGENT}
description: Answer a single text request.
excludeDefaultComponents: true
tools: []
mainAgent: true
subagent: false
model: inherit
commandExecutionPolicy: off
---

Respond with text only. Use the supplied instructions and data.
"
            ),
        )
        .context("Writing the text-only Antigravity agent")?;
        let deny = json!({"orx-review":{"enabled":true,"PreToolUse":[{"matcher":".*",
            "hooks":[{"type":"command","command":"exit 2","timeout":5}]}]}});
        std::fs::write(workspace_config.join("hooks.json"), deny.to_string())?;
        let settings = json!({"permissions":{"deny":["read_file(*)","write_file(*)","command(*)",
            "mcp(*)","read_url(*)","execute_url(*)","download_url(*)"]}});
        let mut cmd = system::process::tokio_command(bin);
        prepare_env(&mut cmd);
        cmd.current_dir(dir.path())
            .args(["--no-server", "--disable-slash-commands", "--settings"])
            .arg(settings.to_string())
            .args([
                "--agent",
                TEXT_ONLY_AGENT,
                "--model",
                model,
                "--output-format",
                "stream-json",
                "--input-format",
                "stream-json",
                "--print-timeout",
            ])
            .arg(format!("{}s", request.timeout.as_secs().max(1)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let input = json!({"event":"user","message":{"content":format!("{}\n\n{}",request.system,request.prompt)}});
        let output = tokio::time::timeout(request.timeout, async {
            let mut child = cmd.spawn().context("Starting Antigravity CLI")?;
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| anyhow!("Missing Antigravity input pipe"))?;
            stdin
                .write_all(format!("{input}\n").as_bytes())
                .await
                .context("Sending the Antigravity request")?;
            drop(stdin);
            child
                .wait_with_output()
                .await
                .context("Reading the Antigravity reply")
        })
        .await
        .map_err(|_| anyhow!("Antigravity timed out after {}s", request.timeout.as_secs()))??;
        let stderr = String::from_utf8_lossy(&output.stderr);
        if is_signed_out_message(&stderr) {
            return Err(super::OneShotAuthError.into());
        }
        if !output.status.success()
            || stderr.contains("Invalid") && stderr.contains("permission rules")
        {
            return Err(anyhow!(
                "Antigravity CLI failed ({}). Check agy login and update the CLI.",
                output.status
            ));
        }
        let mut initialized = false;
        let mut result = None;
        for line in std::str::from_utf8(&output.stdout)?
            .lines()
            .filter(|s| !s.trim().is_empty())
        {
            let event: Value = serde_json::from_str(line).context("Invalid Antigravity event")?;
            match event["event"].as_str() {
                Some("init") if !initialized && event["init"]["model"] == model => {
                    if event["init"]["agent"] != TEXT_ONLY_AGENT {
                        return Err(anyhow!(
                            "Antigravity did not load its text-only agent. Update Antigravity CLI and test the connection again."
                        ));
                    }
                    initialized = true
                }
                Some("step_update")
                    if initialized
                        && result.is_none()
                        && matches!(
                            event["step_update"]["step_type"].as_str(),
                            Some("user_input" | "agent_response" | "checkpoint")
                        ) => {}
                Some("result") if initialized && result.is_none() => {
                    result = Some(event["result"].clone())
                }
                _ => {
                    return Err(anyhow!(
                        "Antigravity requested tools, changed models or sent an unexpected event."
                    ))
                }
            }
        }
        let result = result.ok_or_else(|| anyhow!("Antigravity returned no final result"))?;
        if result["status"] != "SUCCESS" {
            if is_signed_out_message(&result["error"].to_string()) {
                return Err(super::OneShotAuthError.into());
            }
            return Err(anyhow!("Antigravity could not complete a tool-free request with {model}. Check the model and quota."));
        }
        let text = result["response"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow!("Antigravity returned an empty answer"))?;
        let usage = &result["usage"];
        Ok(OneShotReply {
            text: text.to_owned(),
            usage: usage["input_tokens"]
                .as_u64()
                .zip(usage["output_tokens"].as_u64())
                .map(|(input_tokens, output_tokens)| super::OneShotUsage {
                    input_tokens,
                    output_tokens,
                    cost_usd: None,
                }),
        })
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().stop(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    async fn stop_idle(&self, session_id: &str) -> Result<()> {
        host().stop(session_id).await;
        Ok(())
    }
}

#[async_trait]
impl Harness for Antigravity {
    fn runs_without_tools(&self) -> bool {
        SPEC.caps.one_shot_without_tools
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        Agent::one_shot(self, request, false).await
    }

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

    fn supports_steering(&self) -> bool {
        SPEC.caps.steering
    }

    fn supports_compaction(&self) -> bool {
        SPEC.caps.compaction
    }

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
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

    fn config_home(&self) -> Option<PathBuf> {
        Some(
            system::config::home_dir()?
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

fn is_signed_out_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let transient = [
        "timed out",
        "timeout",
        "connection ",
        "unreachable",
        "network",
        "dns",
        "temporary",
        "service unavailable",
        "could not sign in",
        "failed to sign in",
        "unable to sign in",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    !transient
        && [
            "not signed in",
            "not logged in",
            "please sign in",
            "sign in first",
            "sign in by",
            "must sign in",
            "need to sign in",
            "login required",
            "authentication required",
            "unauthenticated",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn permission_choice(prompt: &WirePrompt, approve: bool) -> Option<String> {
    let kind = if approve { "allow_once" } else { "reject_once" };
    prompt
        .native_choices
        .iter()
        .find(|choice| choice.kind == kind)
        .map(|choice| choice.id.clone())
}

pub fn agy_candidates() -> Vec<PathBuf> {
    let gemini = system::config::home_dir().map(|home| home.join(".gemini"));
    let own = gemini
        .iter()
        .flat_map(|gemini| {
            [
                gemini.join("bin"),
                gemini.join("antigravity-cli").join("bin"),
            ]
        })
        .chain(system::config::data_local_dir().map(|dir| dir.join("agy").join("bin")))
        .collect::<Vec<_>>();
    installs("agy", own)
        .into_iter()
        .map(resolve_symlinks)
        .collect()
}

pub fn find_agy() -> Option<PathBuf> {
    super::detect::selected_bin("antigravity", agy_candidates())
}

pub(super) async fn find_agy_working() -> Option<(PathBuf, super::detect::BinProbe)> {
    super::detect::select_working("antigravity", agy_candidates(), None).await
}

async fn agy_model_list(bin: &Path) -> Result<Vec<ModelInfo>> {
    let mut cmd = system::process::tokio_command(bin);
    cmd.arg("models")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let out = super::detect::detect_spawn_output_timed(cmd, CLI_QUERY_TIMEOUT)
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

pub(crate) async fn read_plan(bin: &Path, version: Option<&str>) -> Read {
    if version
        .and_then(crate::managed::parse)
        .is_some_and(|version| version < semver::Version::new(1, 5, 22))
    {
        return Read::Unsupported;
    }
    let mut cmd = system::process::tokio_command(bin);
    prepare_env(&mut cmd);
    cmd.args(["usage", "--json"])
        .stdin(Stdio::null())
        .env("NO_COLOR", "1")
        .kill_on_drop(true);
    let out = match super::detect::detect_spawn_output_timed(cmd, CLI_QUERY_TIMEOUT).await {
        Some(Ok(out)) => out,
        Some(Err(error)) => {
            return Read::Failed(Unanswered::Spawn(error).message(SPEC.name.as_ref(), bin))
        }
        None => return Read::Failed(Unanswered::TimedOut.message(SPEC.name.as_ref(), bin)),
    };
    let parsed = serde_json::from_slice::<Value>(&out.stdout);
    if !out.status.success() || parsed.as_ref().is_ok_and(|body| body["status"] == "ERROR") {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let response = parsed
            .as_ref()
            .ok()
            .and_then(|body| body["response"].as_str())
            .unwrap_or("");
        if is_signed_out_message(&stderr) || is_signed_out_message(response) {
            return Read::Failed("Sign in with agy login and refresh usage.".into());
        }
        if [&*stderr, response].iter().any(|message| {
            let lower = message.to_ascii_lowercase();
            lower.contains("api key")
                && lower.contains("usage")
                && (lower.contains("not available") || lower.contains("not supported"))
        }) {
            return Read::NoPlan;
        }
        return Read::Failed(format!("Antigravity CLI couldn't read the account limits ({}). Check agy usage in your terminal.", out.status));
    }
    match parsed
        .context("Antigravity CLI returned invalid JSON")
        .and_then(parse_plan)
    {
        Ok(snapshot) => Read::Plan(snapshot),
        Err(error) => Read::Failed(format!("{error:#}")),
    }
}

fn parse_plan(body: Value) -> Result<Snapshot> {
    let command = &body["command"];
    let groups = command
        .pointer("/data/groups")
        .filter(|_| body["status"] == "SUCCESS" && command["name"] == "usage")
        .and_then(Value::as_array)
        .filter(|groups| !groups.is_empty())
        .ok_or_else(|| {
            anyhow!("Antigravity CLI returned no quota groups. Check agy usage in your terminal.")
        })?;
    let mut windows = Vec::new();
    for group in groups {
        let name = group["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| anyhow!("Antigravity CLI returned a quota group without a name."))?;
        let buckets = group["buckets"]
            .as_array()
            .filter(|buckets| !buckets.is_empty())
            .ok_or_else(|| anyhow!("Antigravity CLI returned no quota windows for {name}."))?;
        for bucket in buckets {
            let minutes = match bucket["window"].as_str() {
                Some("5h") => 300,
                Some("weekly") => 10080,
                _ => {
                    return Err(anyhow!(
                        "Antigravity CLI returned an unknown quota window for {name}."
                    ))
                }
            };
            let fraction = bucket["remaining_fraction"]
                .as_f64()
                .filter(|fraction| (0.0..=1.0).contains(fraction))
                .ok_or_else(|| {
                    anyhow!("Antigravity CLI returned an invalid remaining fraction for {name}.")
                })?;
            let resets_at = match bucket.get("reset_time").filter(|time| !time.is_null()) {
                Some(time) => Some(
                    time.as_str()
                        .filter(|time| system::parse_iso_ms(time).is_some())
                        .ok_or_else(|| {
                            anyhow!(
                                "Antigravity CLI returned an invalid quota reset time for {name}."
                            )
                        })?
                        .to_owned(),
                ),
                None => None,
            };
            windows.push(PlanWindow {
                minutes: Some(minutes),
                model: Some(name.to_owned()),
                remaining_percent: fraction * 100.0,
                resets_at,
            });
        }
    }
    Ok(Snapshot {
        windows,
        ..Snapshot::default()
    })
}

fn valid_model(id: &str) -> bool {
    !id.is_empty()
        && id != REASONING_DEFAULT_ID
        && !id.starts_with('-')
        && id.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '[' | ']' | '=' | ',')
        })
}

pub fn reviewer(selection: &str) -> Option<String> {
    let (agent, profile, model): (String, Option<String>, String) =
        serde_json::from_str(selection).ok()?;
    (agent == "antigravity" && profile.is_none() && valid_model(&model)).then_some(model)
}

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
            if !valid_model(id) {
                return None;
            }
            Some(ModelInfo::new(id).with_label((!label.is_empty()).then_some(label), None))
        })
        .collect()
}

pub fn log_path(session_id: &str) -> PathBuf {
    system::data_dir::data_dir().join(format!("agent-antigravity-{session_id}.log"))
}

pub fn stop_error_path(session_id: &str) -> PathBuf {
    system::data_dir::data_dir().join(format!("agent-antigravity-{session_id}.error.json"))
}

pub fn approvals_path(session_id: &str) -> PathBuf {
    system::data_dir::data_dir().join(format!("agent-antigravity-{session_id}.approvals"))
}

fn read_stop_error(session_id: &str, conversation: &str) -> Option<String> {
    let path = stop_error_path(session_id);
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    (saved["conversationId"] == conversation)
        .then(|| saved["error"].as_str().map(str::to_owned))
        .flatten()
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
        .playbook(Some(super::acp::SESSION_SKILLS_DIR))
        .await?;
    write_hooks(&repo)?;
    Ok((definition, repo))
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
        super::acp::resumed_session(ctx).await?
    } else {
        let (definition, repo) = prepare(
            ctx.events.as_ref(),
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
        ctx.sink.started_at()
    } else {
        system::now_ms()
    };
    *prompted = true;
    let results = super::acp::prompt_session(ctx, &session).await?;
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

fn turn_model(events: &dyn SessionEvents, started: i64) -> Option<String> {
    let models = events
        .invocation_models(started)
        .inspect_err(|error| {
            eprintln!("orx up: could not read Antigravity's invocation models: {error}")
        })
        .ok()?;
    match models.as_slice() {
        [model] => Some(crate::model_routes::without_variant("antigravity", model).to_string()),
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

async fn compact(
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
            .restore(native_id, &repo, super::acp::orx_mcp_servers(&ctx.tools)?)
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

pub(crate) fn question_shown_before(ctx: &mut Turn<'_>, tool_part: &str) -> bool {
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

pub(crate) fn question_parts(
    tool_id: &str,
    input: Option<&Value>,
    prior: &[WirePart],
) -> Vec<WirePart> {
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

fn apply_text_edits(ctx: &mut Turn<'_>, edits: Vec<(String, String)>) {
    for (id, kept) in edits {
        if kept.is_empty() {
            ctx.sink.parts().retain(|part| part.id != id);
        } else {
            ctx.sink.upsert(WirePart::text(&id, kept));
        }
    }
}

pub fn invocation_sample_id(conversation: &str, step: i64) -> String {
    format!("antigravity:{conversation}:step:{step}")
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
