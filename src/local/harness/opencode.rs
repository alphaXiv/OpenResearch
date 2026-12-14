use crate::store::StoreExt;
pub use orx_agents::harness::opencode::*;

use std::collections::HashSet;

use std::path::{Path, PathBuf};

use std::time::Duration;

use async_trait::async_trait;

use serde_json::{json, Value};

use super::detect::{BinProbe, HarnessAuthState, HarnessInfo, ModelInfo};

use super::options::{HarnessOptions, PermissionMode};

use super::{
    Adoption, CompactCtx, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction,
    TurnFailure, TurnOutcome, TurnResult,
};

use crate::error::{anyhow, Result};

use crate::local::chat::{ResumeCtx, TurnCtx};

use crate::local::harness::api::{
    ContextUsage, DeliveryState, PromptAnswer, WirePart, WirePrompt, WireQuestionOption,
};

use crate::local::native_store::{self, NativeStore};

use crate::local::opencode::find_opencode;

use orx_system::net::is_loopback_url;

#[path = "opencode_v2.rs"]
mod v2;

async fn detect_at(snapshot: bool) -> Option<HarnessInfo> {
    let mut info = HarnessInfo::new(OpenCode.spec().id, OpenCode.spec().name);
    let mut config = Value::Null;
    if let Ok(discovered) = find_opencode() {
        if snapshot {
            info.record_bin(&discovered, BinProbe::Unknown);
            config = snapshot_config().0;
        } else {
            match super::detect::timed_probe(
                "opencode",
                "resolve",
                crate::local::opencode::resolve_binary(),
            )
            .await
            {
                Ok(binary) => {
                    info.record_bin(
                        &binary.path,
                        BinProbe::Answered(Some(binary.version.clone())),
                    );
                    return Some(v2::detect(binary, info).await);
                }
                Err(error) => info.record_bin(&discovered, BinProbe::Broken(error.to_string())),
            }
        }
    }
    let providers: Vec<_> = opencode_providers()
        .into_iter()
        .filter(|id| provider_enabled(&config, id))
        .collect();
    if !providers.is_empty() {
        info.authenticated = true;
        info.auth_method = Some("oauth");
        info.account = Some(providers.join(", "));
    }
    const PROVIDER_KEYS: &[(&str, &str)] = &[
        ("anthropic", "ANTHROPIC_API_KEY"),
        ("openai", "OPENAI_API_KEY"),
        ("openrouter", "OPENROUTER_API_KEY"),
        ("google", "GEMINI_API_KEY"),
        ("google", "GOOGLE_API_KEY"),
        ("groq", "GROQ_API_KEY"),
        ("xai", "XAI_API_KEY"),
        ("deepseek", "DEEPSEEK_API_KEY"),
    ];
    if !info.authenticated
        && (crate::local::local_models::configures_remote()
            || PROVIDER_KEYS.iter().any(|(id, key)| {
                provider_enabled(&config, id) && super::detect::api_key(key).is_some()
            }))
    {
        info.authenticated = true;
        info.auth_method = Some("apiKey");
    }
    info.configured_model = config
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if !info.authenticated && !local_providers(&config).is_empty() {
        info.auth_method = Some("local");
    }
    if info.install_broken {
        info.agent_note = Some(info.broken_note("Reinstall it"));
    } else if !info.installed {
        info.agent_note = Some(
            "Install OpenCode, then configure a local model or sign in with `opencode auth login`."
                .to_string(),
        );
    }
    if info.auth_state == HarnessAuthState::Unknown && !config.is_null() {
        info.auth_state = if info.authenticated {
            HarnessAuthState::Ready
        } else {
            HarnessAuthState::NeedsLogin
        };
    }
    if let Err(error) = crate::local::local_models::read() {
        info.agent_note = Some(error.to_string());
    }
    info.found_providers = found_providers([], &Value::Null);
    Some(info)
}

#[async_trait]
impl Harness for OpenCode {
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

    async fn compact(&self, ctx: &CompactCtx) -> Result<CompactOutcome> {
        let Some(native_id) = ctx.native_session_id.as_deref() else {
            return Ok(CompactOutcome::Fallback);
        };
        ctx.host
            .opencode
            .compact(
                &ctx.project,
                &ctx.session_id,
                native_id,
                ctx.model.as_deref(),
            )
            .await?;
        Ok(CompactOutcome::Native)
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(self.one_shot_without_tools(request).await?.text)
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        let _in_use = super::managed::OPENCODE_IN_USE.read().await;
        let model = selected_generation_model(request.model)?.to_owned();
        let binary = crate::local::opencode::resolve_binary().await?;
        let message = format!("{}\n\n{}", request.system, request.prompt);
        let text = v2::generate(binary, Some(model.clone()), message, request.timeout).await?;
        if text.trim().is_empty() {
            return Err(anyhow!("{model} answered with no text"));
        }
        Ok(OneShotReply { text, usage: None })
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        detect_at(false).await
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        detect_at(true).await
    }

    async fn adopt(
        &self,
        chat: &std::sync::Arc<crate::local::chat::ChatHost>,
        adoption: Adoption,
    ) -> Result<()> {
        chat.opencode.adopt(adoption).await
    }

    async fn run_turn(&self, ctx: &mut TurnCtx) -> TurnResult {
        run_turn(ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.delivery_state()))
    }

    async fn resume_from_prompt(
        &self,
        ctx: &ResumeCtx,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        let plan_mode = plan_exit_transition(prompt, answer);
        if let Some(plan_mode) = plan_mode {
            ctx.host.set_plan_mode(&ctx.session_id, plan_mode).await?;
            if let Err(err) = reply_inline(ctx, prompt, answer).await {
                let _ = ctx.host.set_plan_mode(&ctx.session_id, true).await;
                return Err(err);
            }
            return Ok(ResumeAction::Handled { plan_mode: None });
        }
        reply_inline(ctx, prompt, answer).await?;
        Ok(ResumeAction::Handled { plan_mode: None })
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(super::xdg_config_home().join("opencode"))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        self.config_home()
            .map(|home| vec![home.join("skills")])
            .unwrap_or_default()
    }
}

pub(crate) fn free_models_offered() -> bool {
    crate::store::Store::open()
        .and_then(|store| store.ui_state())
        .map_or(true, |state| state.opencode_free_models)
}

async fn reply_inline(ctx: &ResumeCtx, prompt: &WirePrompt, answer: &PromptAnswer) -> Result<()> {
    // The reply only lands if the turn is still paused waiting for it. If the
    // turn already ended (errored / interrupted), serve may still accept the
    // POST but no one is consuming the resumed stream, so the reply would be
    // lost and the card would falsely mark answered.
    if !ctx.is_busy().await {
        ctx.host
            .resolve_zombie_prompt(&ctx.session_id, &answer.prompt_id);
        return Err(anyhow!(
            "this turn is no longer running — its prompt can't be answered"
        ));
    }
    let endpoint = ctx
        .host
        .opencode
        .endpoint_for(&ctx.session_id)
        .await
        .ok_or_else(|| anyhow!("OpenCode serve is not running"))?;
    v2::reply(ctx, &endpoint, prompt, answer).await
}

async fn ensure_runtime(
    ctx: &mut TurnCtx,
    store: NativeStore,
    binary: crate::local::opencode::ResolvedBinary,
    database: PathBuf,
) -> Result<crate::local::opencode::AgentStatus> {
    let host = ctx.host.clone();
    let project = ctx.project.clone();
    let session = ctx.session_id.clone();
    let model = ctx.model.clone();
    let (sender, mut progress) = tokio::sync::watch::channel("Preparing OpenCode".to_string());
    let setup = host.opencode.ensure(
        &project,
        &session,
        model.as_deref(),
        crate::local::opencode::ResolvedRuntime {
            binary,
            database,
            store,
        },
        sender,
    );
    tokio::pin!(setup);
    let mut progress_open = true;
    let result = loop {
        tokio::select! {
            result = &mut setup => break result,
            changed = progress.changed(), if progress_open => {
                if changed.is_err() { progress_open = false; continue; }
                let mut part = WirePart::tool("opencode-setup", "OpenCode", "running", None);
                if let Some(state) = &mut part.state { state.title = Some(progress.borrow().clone()); }
                ctx.upsert_part(part);
                ctx.flush()?;
            }
        }
    };
    if let Some(state) = ctx
        .assistant
        .parts
        .iter_mut()
        .find(|part| part.id == "opencode-setup")
        .and_then(|part| part.state.as_mut())
    {
        state.status = if result.is_ok() { "completed" } else { "error" }.into();
        state.error = result.as_ref().err().map(ToString::to_string);
    }
    ctx.flush()?;
    result
}

async fn run_turn(ctx: &mut TurnCtx) -> Result<()> {
    let _in_use = super::managed::OPENCODE_IN_USE.read().await;
    ctx.host.opencode.release_resume(&ctx.session_id).await;
    if let Some(resume) = ctx.resume.take() {
        return v2::resume_turn(ctx, resume).await;
    }
    if let Some(model) = ctx.model.as_deref() {
        crate::commands::up::model_feed::ensure_offered(model)?;
    }
    ctx.host.resolve_stale_prompts(&ctx.session_id, true)?;

    let native_session = match ctx.native_session_id.clone() {
        Some(id) => tokio::task::spawn_blocking(move || native_store::opencode_session(&id))
            .await
            .map_err(|error| anyhow!("OpenCode session lookup failed: {error}"))??,
        None => None,
    };
    let store = native_session
        .as_ref()
        .map(|session| session.store)
        .unwrap_or(NativeStore::Isolated);
    if ctx.native_session_id.is_some() && native_session.is_none() {
        if let Some(recovery) = super::native_recovery_context(ctx, "OpenCode")? {
            ctx.text = format!("{recovery}\n\n{}", ctx.text);
        }
        ctx.native_session_id = None;
    }

    let binary = crate::local::opencode::resolve_binary().await?;
    let database = match native_session {
        Some(session) => session.path,
        None => native_store::prepare_opencode(store)?,
    };
    v2::run_turn(ctx, store, binary, database).await
}

fn surface_card(ctx: &mut TurnCtx, card: WirePrompt) {
    let part_id = card
        .native_id
        .clone()
        .unwrap_or_else(|| format!("prompt-{}", ctx.assistant.parts.len()));
    ctx.upsert_part(WirePart::prompt(part_id, card));
}
