mod account;
mod cards;
mod config;
mod events;
pub mod host;
mod one_shot;
mod subagents;
mod turn;
mod usage;

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use super::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, DeliveryState, DetectInput, EndReason,
    InterruptOutcome, PromptAnswer, Reconcile, SessionEvents, SessionRef, TurnInput, TurnSink,
    WirePart, WirePrompt,
};
use super::detect::{read_json, HarnessInfo};
use super::options::{HarnessOptions, OptionChoice, PermissionMode, PlanActivation};
use super::{
    synthesize_resume, Adoption, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction,
    TurnFailure, TurnOutcome, TurnResult,
};
use crate::codex::host::{host, CodexClient, TurnEvent};
use crate::native_store::{self, NativeStore};
use account::codex_model_list;
pub use account::{codex_luna, consume_reset, read_plan, AccountError, ResetOutcome};
use cards::user_input_reply;
use config::{
    apply_codex_catalog, find_codex_working, parse_custom_provider, read_auth, CodexConfig,
};
pub(crate) use config::{codex_candidates, provider_env_key, read_profile_auth};
pub use config::{detect_profile, find_codex, find_codex_required};
use events::{error_message, reconcile_items, settle_interrupted_parts};
use one_shot::{codex_exec_one_shot, codex_one_shot};
use system::error::{anyhow, Result};
use turn::{
    add_orx_servers, app_server_supported, codex_native_session, codex_playbook,
    codex_thread_setup, codex_turn_config, config_supports_auto_review, event_turn_id,
    has_chatgpt_oauth, run_turn_app_server, Turn,
};
use usage::record_unowned;
pub use usage::{capture_reroute, reroute_key, running_turn_model, unowned_usage};

const CODEX_REASONING_LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];

pub struct Codex;

impl Codex {
    async fn detect_at(&self, snapshot: bool) -> Option<HarnessInfo> {
        let mut info = HarnessInfo::new(self.id(), self.name());
        let home = native_store::codex_home(NativeStore::Legacy);
        let config_path = home.join("config.toml");
        let (config_raw, config_unreadable) = match std::fs::read_to_string(&config_path) {
            Ok(raw) => {
                let bad = toml::from_str::<CodexConfig>(&raw).is_err();
                (Some(raw), bad)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, false),
            Err(_) => (None, true),
        };
        let custom_provider = config_raw.as_deref().and_then(parse_custom_provider);

        if let Some(provider) = custom_provider.as_ref() {
            info.auth_method = provider.env_key.as_ref().map(|_| "apiKey");
            info.auth_provider = Some(provider.id.clone());
            if provider.is_ready() {
                info.authenticated = true;
            } else if let Some(key) = provider.env_key.as_deref() {
                info.agent_note = Some(format!(
                    "Set `{key}` for the configured Codex model provider."
                ));
            }
        } else {
            if !config_unreadable {
                info.auth_provider = Some("openai".to_string());
            }
            read_auth(&home, &mut info);
        }

        let want_catalog = !snapshot
            && info.authenticated
            && custom_provider
                .as_ref()
                .is_none_or(|provider| provider.has_model_catalog);
        let mut catalog = None;
        if snapshot {
            super::detect::record_selected(
                &mut info,
                true,
                "codex",
                find_codex,
                find_codex_working(),
            )
            .await;
        } else {
            let (selected, probed) = super::detect::select_and_speculate(
                "codex",
                codex_candidates(),
                None,
                move |bin| async move {
                    if want_catalog {
                        codex_model_list(&bin, None).await
                    } else {
                        None
                    }
                },
            )
            .await;
            if let Some((bin, probe)) = selected {
                info.record_bin(&bin, probe);
            }
            catalog = probed.flatten();
        }

        if info.installed && !info.install_broken {
            info.auth_state = if info.authenticated {
                super::HarnessAuthState::Ready
            } else if custom_provider.is_none()
                && home.join("auth.json").exists()
                && read_json(home.join("auth.json")).is_none()
            {
                super::HarnessAuthState::Unknown
            } else {
                super::HarnessAuthState::NeedsLogin
            };
        }
        info.agent_ready = info.ready();
        if info.agent_ready {
            apply_codex_catalog(
                &mut info,
                config_raw.as_deref(),
                catalog.as_ref(),
                want_catalog,
                snapshot,
            );
        } else if info.install_broken {
            info.agent_note = Some(info.broken_note("Reinstall it"));
        } else if info.agent_note.is_some() {
        } else if info.installed {
            info.agent_note = Some("Sign in with `codex login` to chat with it here.".to_string());
        } else {
            info.agent_note = Some("Install Codex, then sign in with `codex login`.".to_string());
        }
        Some(info)
    }
}

const COMPACT_TURN_TIMEOUT: Duration = Duration::from_secs(300);

async fn resume_for_compaction(
    client: &CodexClient,
    thread_id: &str,
    path: &Path,
    mut setup: Value,
) -> Result<()> {
    if client.resumed_thread().as_deref() == Some(thread_id) {
        return Ok(());
    }
    setup["threadId"] = Value::String(thread_id.to_string());
    setup["path"] = Value::String(path.to_string_lossy().into_owned());
    let resumed = client.request("thread/resume", setup).await?;
    if resumed.pointer("/thread/id").and_then(Value::as_str) != Some(thread_id) {
        return Err(anyhow!(
            "Codex resumed a different thread — cannot compact this chat"
        ));
    }
    client.set_thread_model(resumed.get("model").and_then(Value::as_str));
    client.set_resumed_thread(thread_id);
    Ok(())
}

static SPEC: AgentSpec = AgentSpec {
    id: Cow::Borrowed("codex"),
    name: Cow::Borrowed("OpenAI Codex"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        forks_at_message: false,
        requires_model: false,
        fresh_branches: false,
    },
};

#[async_trait]
impl Agent for Codex {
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
        if ctx.resume.is_none() && !app_server_supported().await {
            ctx.mark_delivery(DeliveryState::NotSent);
            return Err(TurnFailure::adapter(
                anyhow!("OpenResearch needs Codex 0.144 or newer. Update Codex, then send the message again."),
                ctx.delivery_state(),
            ));
        }
        run_turn_app_server(&mut ctx)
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
        match prompt.kind.as_str() {
            "plan" => {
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
                    (synthesize_resume("plan", answer).0, true)
                };
                Ok(ResumeAction::SendMessage {
                    text,
                    mode: None,
                    plan_mode: Some(plan_mode),
                })
            }
            "question" if prompt.native_id.is_none() => {
                if !answer.approve {
                    return Ok(ResumeAction::Handled { plan_mode: None });
                }
                let (text, shown) = answer.as_written(answer.async_question_text(prompt)?);
                session.events.steer(text, shown).await?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            "permission" | "question" => {
                if !session.events.is_busy().await {
                    session.events.resolve_zombie_prompt(&answer.prompt_id);
                    return Err(anyhow!(
                        "this turn is no longer running — its prompt can't be answered"
                    ));
                }
                let native = prompt
                    .native_id
                    .as_deref()
                    .ok_or_else(|| anyhow!("codex prompt has no reply id"))?;
                let rpc_id: Value = serde_json::from_str(native)
                    .map_err(|_| anyhow!("codex prompt reply id is invalid"))?;
                let client = host()
                    .client_for(&session.session_id)
                    .await
                    .ok_or_else(|| {
                        anyhow!("Codex app-server is not running — cannot deliver the reply")
                    })?;
                let reply = if prompt.kind == "permission" {
                    client.approval_reply(&rpc_id, answer.approve)
                } else {
                    user_input_reply(prompt, answer)?
                };
                client.respond(&rpc_id, reply).await?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            other => Err(anyhow!("codex cannot reply to a `{other}` prompt")),
        }
    }

    async fn interrupt(
        &self,
        session_id: &str,
        _native_session_id: Option<&str>,
        _steers: &[String],
    ) -> InterruptOutcome {
        let items = host().interrupt_session(session_id).await;
        InterruptOutcome {
            reconcile: items.map(|items| -> Reconcile {
                Box::new(move |parts: &mut Vec<WirePart>| {
                    reconcile_items(parts, &items);
                    settle_interrupted_parts(parts);
                })
            }),
            ..Default::default()
        }
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        if adoption.state["per_turn"] == true {
            return Err(anyhow!(
                "This Codex turn ran through `codex exec`, which OpenResearch no longer runs. Send the message again."
            ));
        }
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        let Some(thread_id) = input.native_session_id.as_deref() else {
            return Ok(CompactOutcome::Fallback);
        };
        if !app_server_supported().await {
            return Ok(CompactOutcome::Fallback);
        }
        if let Some(profile) = &input.profile {
            crate::profiles::prepare(profile, "codex")?;
        }
        let live = host().client_for(&input.session_id).await;
        let client = match live {
            Some(client)
                if client.resumed_thread().as_deref() == Some(thread_id)
                    && client.profile == input.profile =>
            {
                client
            }
            _ => {
                let Some(session) =
                    codex_native_session(thread_id, input.profile.is_some()).await?
                else {
                    if input.profile.is_some() {
                        return Ok(CompactOutcome::Fallback);
                    }
                    return Err(anyhow!(
                        "Codex's saved thread is missing — cannot compact this chat"
                    ));
                };
                let (repo, playbook_md) = codex_playbook(events.as_ref()).await?;
                let client = host()
                    .ensure(
                        &input.session_id,
                        session.store,
                        input.profile.as_deref(),
                        events.clone(),
                    )
                    .await?;
                let config = match codex_turn_config(&client, &repo).await {
                    Err(_) if input.permission_mode == Some(PermissionMode::Bypass) => Value::Null,
                    config => config?,
                };
                let auto_review_supported = config_supports_auto_review(&config)
                    && super::detect::api_key("OPENAI_BASE_URL").is_none();
                let chatgpt_auth = auto_review_supported
                    && has_chatgpt_oauth(client.native_store(), input.profile.as_deref());
                let mut setup = codex_thread_setup(
                    &repo,
                    &playbook_md,
                    input.permission_mode,
                    auto_review_supported,
                    input.model.as_deref(),
                    input.service_tier.as_deref(),
                )?;
                add_orx_servers(&mut setup, &config, &input.tools, chatgpt_auth)?;
                resume_for_compaction(&client, thread_id, &session.path, setup).await?;
                client
            }
        };
        // `thread/compact/start` only starts a turn: codex compacts in the
        // background and reports through the same stream a prompt would, so the
        // request returning is not the compaction being done.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let _route = client.register_turn(tx);
        client
            .request(
                "thread/compact/start",
                serde_json::json!({ "threadId": thread_id }),
            )
            .await?;
        let mut compaction_turn: Option<String> = None;
        let settle = async {
            loop {
                let Some(event) = rx.recv().await else {
                    return Err(anyhow!("codex stopped reporting during compaction"));
                };
                let event = match event {
                    TurnEvent::At { event, .. } => *event,
                    event => event,
                };
                let (method, params) = match event {
                    TurnEvent::At { .. } => unreachable!("nested Codex event offset"),
                    TurnEvent::StartResult(_) => continue,
                    TurnEvent::Notification { method, params } => (method, params),
                    TurnEvent::Request { id, .. } => {
                        let _ = client.respond_decline(&id).await;
                        continue;
                    }
                    TurnEvent::Closed => return Err(anyhow!("codex closed during compaction")),
                };
                if params.get("threadId").and_then(Value::as_str) != Some(thread_id) {
                    record_unowned(events.as_ref(), client.turn_models(), &method, &params);
                    continue;
                }
                let event_turn = event_turn_id(&params);
                match method.as_str() {
                    "turn/started" if compaction_turn.is_none() => {
                        compaction_turn = event_turn.map(str::to_string);
                    }
                    "turn/completed"
                        if compaction_turn.is_some()
                            && event_turn == compaction_turn.as_deref() =>
                    {
                        let turn = params.get("turn").cloned().unwrap_or(Value::Null);
                        match turn.get("status").and_then(Value::as_str).unwrap_or("") {
                            "completed" => return Ok(()),
                            "inProgress" => {}
                            "failed" => {
                                return Err(anyhow!(
                                    "codex compaction failed: {}",
                                    error_message(turn.get("error"))
                                ))
                            }
                            other => {
                                return Err(anyhow!("codex compaction ended as `{other}`"));
                            }
                        }
                    }
                    _ => {}
                }
            }
        };
        match tokio::time::timeout(COMPACT_TURN_TIMEOUT, settle).await {
            Ok(result) => result?,
            Err(_) => {
                if let Some(turn_id) = compaction_turn {
                    let _ = client
                        .request(
                            "turn/interrupt",
                            serde_json::json!({ "threadId": thread_id, "turnId": turn_id }),
                        )
                        .await;
                }
                return Err(anyhow!(
                    "codex did not finish compacting within {}s",
                    COMPACT_TURN_TIMEOUT.as_secs()
                ));
            }
        }
        Ok(CompactOutcome::Native)
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        let bin = find_codex().ok_or_else(|| anyhow!("{} is not installed", SPEC.name))?;
        if tools {
            let text = codex_one_shot(&bin, request).await?;
            Ok(OneShotReply { text, usage: None })
        } else {
            codex_exec_one_shot(&bin, request, true).await
        }
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().kill_session(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    fn start(&self, _events: Arc<dyn super::api::HostEvents>) {
        host().start_reaper();
    }
}

#[async_trait]
impl Harness for Codex {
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

    fn supports_steering(&self) -> bool {
        SPEC.caps.steering
    }

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, true).await?.text)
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
                    OptionChoice::described(
                        "ask",
                        "Ask for approval",
                        "Ask before commands that need elevated access",
                    ),
                    OptionChoice::described(
                        "approve-for-me",
                        "Approve for me",
                        "Codex reviews approval requests automatically",
                    ),
                    OptionChoice::described(
                        "full-access",
                        "Full access",
                        "Run without sandbox or approval prompts",
                    ),
                ],
                "approve-for-me",
                PlanActivation::Command,
            )
            .with_reasoning_levels(&CODEX_REASONING_LEVELS)
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::codex_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        [
            system::config::home_dir().map(|home| home.join(".agents/skills")),
            self.config_home().map(|home| home.join("skills")),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn skill_target(&self) -> Option<PathBuf> {
        Some(
            system::config::home_dir()?
                .join(".agents")
                .join("skills")
                .join("orx")
                .join("SKILL.md"),
        )
    }

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn extra_skill_targets(&self) -> Vec<(PathBuf, &'static str)> {
        vec![(
            native_store::codex_home(NativeStore::Legacy)
                .join("prompts")
                .join("orx.md"),
            super::CODEX_PROMPT,
        )]
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(".agents/skills")
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        type Inventory = (std::time::Instant, PathBuf, Vec<(String, PathBuf)>);
        static CACHE: std::sync::Mutex<Option<Inventory>> = std::sync::Mutex::new(None);
        let home = native_store::codex_home(NativeStore::Legacy);
        let mut cache = CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, cached_home, dirs)) = &*cache {
            if *cached_home == home && at.elapsed() < Duration::from_secs(60) {
                return dirs.clone();
            }
        }
        let worker_home = home.clone();
        let dirs = std::thread::spawn(move || {
            let bin = find_codex()?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?;
            runtime.block_on(async {
                let mut cmd = system::process::tokio_command(bin);
                cmd.args(["plugin", "list", "--json"])
                    .env("CODEX_HOME", &worker_home)
                    .current_dir(std::env::temp_dir())
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true);
                let output = tokio::time::timeout(Duration::from_secs(5), cmd.output())
                    .await
                    .ok()?
                    .ok()?;
                if !output.status.success() {
                    return None;
                }
                let inventory = serde_json::from_slice::<Value>(&output.stdout).ok()?;
                Some(installed_plugin_skills_dirs(&worker_home, &inventory))
            })
        })
        .join()
        .ok()
        .flatten()
        .unwrap_or_default();
        *cache = Some((std::time::Instant::now(), home, dirs.clone()));
        dirs
    }
}

fn installed_plugin_skills_dirs(home: &Path, inventory: &Value) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Some(plugins) = inventory.get("installed").and_then(Value::as_array) else {
        return out;
    };
    for plugin in plugins {
        if plugin.get("enabled").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let parts: Option<Vec<_>> = ["marketplaceName", "name", "version"]
            .iter()
            .map(|key| plugin.get(key)?.as_str())
            .collect();
        let Some(parts) = parts else { continue };
        if parts.iter().any(|part| {
            part.is_empty() || *part == "." || *part == ".." || part.contains(['/', '\\'])
        }) {
            continue;
        }
        let root = parts
            .iter()
            .fold(home.join("plugins/cache"), |path, part| path.join(part));
        let Ok(root) = root.canonicalize() else {
            continue;
        };
        let manifest = read_json(root.join(".codex-plugin/plugin.json"))
            .or_else(|| read_json(root.join(".claude-plugin/plugin.json")));
        let Some(manifest) = manifest else { continue };
        let paths: Vec<&str> = match manifest.get("skills") {
            Some(Value::String(path)) => vec![path],
            Some(Value::Array(paths)) => paths.iter().filter_map(Value::as_str).collect(),
            None => vec!["skills"],
            _ => continue,
        };
        for path in paths {
            let Ok(dir) = root.join(path).canonicalize() else {
                continue;
            };
            if dir.starts_with(&root) && dir.is_dir() {
                out.push((parts[1].to_string(), dir));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}
