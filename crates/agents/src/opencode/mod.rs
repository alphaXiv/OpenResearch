use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use super::detect::{read_json, BinProbe, HarnessAuthState, HarnessInfo, ModelInfo};
use super::options::{
    HarnessOptions, OptionChoice, PermissionMode, PlanActivation, REASONING_DEFAULT_ID,
};
use super::{
    Adoption, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction, TurnFailure,
    TurnOutcome, TurnResult,
};
use crate::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, ContextUsage, DeliveryState, DetectInput, EndReason,
    InterruptOutcome, PromptAnswer, SessionEvents, SessionRef, Steering, TokenCounts, TurnInput,
    TurnSink, WirePart, WirePrompt, WireQuestionOption, WireToolState,
};
use crate::local_models::is_loopback_url;
use crate::native_store::{self, NativeStore};
use crate::opencode::host::{find_opencode, host, Launch};
use system::error::{anyhow, Result};

pub mod host;
pub mod signin;
mod v2;

pub struct OpenCode;

impl OpenCode {
    async fn detect_at(&self, input: &DetectInput) -> Option<HarnessInfo> {
        let snapshot = input.snapshot;
        let mut info = HarnessInfo::new(self.id(), self.name());
        let mut config = Value::Null;
        if let Ok(discovered) = find_opencode() {
            if snapshot {
                info.record_bin(&discovered, BinProbe::Unknown);
                config = snapshot_config().0;
            } else {
                match super::detect::timed_probe(
                    "opencode",
                    "resolve",
                    crate::opencode::host::resolve_binary(),
                )
                .await
                {
                    Ok(binary) => {
                        info.record_bin(
                            &binary.path,
                            BinProbe::Answered(Some(binary.version.clone())),
                        );
                        return Some(v2::detect(binary, info, input.offer_free_models).await);
                    }
                    Err(error)
                        if error
                            .downcast_ref::<crate::opencode::host::VersionCheckTimedOut>()
                            .is_some()
                            || error
                                .downcast_ref::<std::io::Error>()
                                .is_some_and(|e| !super::detect::is_broken_spawn_io(e)) =>
                    {
                        info.record_bin(&discovered, BinProbe::Unknown);
                        info.agent_note = Some(error.to_string());
                        info.found_providers = found_providers([], &Value::Null);
                        return Some(info);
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
        if !info.authenticated && crate::local_models::configures_remote() {
            info.authenticated = true;
            info.auth_method = Some("apiKey");
        }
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
        if info.authenticated {
            info.auth_state = HarnessAuthState::Ready;
        }
        if let Err(error) = crate::local_models::read() {
            info.agent_note = Some(error.to_string());
        }
        info.found_providers = found_providers([], &Value::Null);
        Some(info)
    }
}

static SPEC: AgentSpec = AgentSpec {
    id: Cow::Borrowed("opencode"),
    name: Cow::Borrowed("OpenCode"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        forks_at_message: false,
        requires_model: true,
        fresh_branches: false,
    },
};

#[async_trait]
impl Agent for OpenCode {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        self.detect_at(input).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let steering = sink.take_steering();
        let mut ctx = Ctx {
            input,
            sink,
            steering,
        };
        run_turn(&mut ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.sink.delivery()))
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        if let Some(plan_mode) = plan_exit_transition(prompt, answer) {
            session.events.set_plan_mode(plan_mode).await?;
            if let Err(err) = reply_inline(session, prompt, answer).await {
                let _ = session.events.set_plan_mode(true).await;
                return Err(err);
            }
            return Ok(ResumeAction::Handled { plan_mode: None });
        }
        reply_inline(session, prompt, answer).await?;
        Ok(ResumeAction::Handled { plan_mode: None })
    }

    async fn interrupt(
        &self,
        session_id: &str,
        native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome {
        match native_session_id {
            Some(native_id) => host().interrupt(session_id, native_id, steers).await,
            None => InterruptOutcome::default(),
        }
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        let Some(native_id) = input.native_session_id.as_deref() else {
            return Ok(CompactOutcome::Fallback);
        };
        let launch = Launch {
            project_id: input.project_id.clone(),
            events,
            tools: input.tools.clone(),
            permission_mode: input.permission_mode,
        };
        host()
            .compact(
                &launch,
                &input.session_id,
                native_id,
                input.model.as_deref(),
            )
            .await?;
        Ok(CompactOutcome::Native)
    }

    async fn one_shot(&self, request: OneShot<'_>, _tools: bool) -> Result<OneShotReply> {
        let _in_use = super::managed::OPENCODE_IN_USE.read().await;
        let model = selected_generation_model(request.model)?.to_owned();
        let binary = crate::opencode::host::resolve_binary().await?;
        let message = format!("{}\n\n{}", request.system, request.prompt);
        let text = v2::generate(binary, Some(model.clone()), message, request.timeout).await?;
        if text.trim().is_empty() {
            return Err(anyhow!("{model} answered with no text"));
        }
        Ok(OneShotReply { text, usage: None })
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().kill_session(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    async fn compact_ready(
        &self,
        session_id: &str,
        model: Option<&str>,
        native_session_id: Option<&str>,
    ) -> Result<()> {
        if model.is_none_or(|model| model.trim().is_empty())
            && (native_session_id.is_none() || host().resident_model(session_id).await.is_none())
        {
            return Err(anyhow!(
                "Select an OpenCode model before compacting this chat"
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl Harness for OpenCode {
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

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, false).await?.text)
    }

    fn runs_without_tools(&self) -> bool {
        SPEC.caps.one_shot_without_tools
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        Agent::one_shot(self, request, false).await
    }

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
    }

    fn supports_steering(&self) -> bool {
        SPEC.caps.steering
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none().with_permission_choices(
            vec![
                OptionChoice::described("manual", "Manual", "Always ask before making changes"),
                OptionChoice::described(
                    "auto",
                    "Auto",
                    "Uses the same model to review each command, and asks you when unsure",
                ),
                OptionChoice::described(
                    "auto-approve",
                    "Full access",
                    "Approve every request without asking, except actions you have denied",
                ),
            ],
            "auto-approve",
            PlanActivation::Command,
        )
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(super::xdg_config_home().join("opencode"))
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
        Some(".opencode/skills")
    }
}

pub async fn install_shim() -> Result<()> {
    let target = OpenCode
        .skill_target()
        .ok_or_else(|| anyhow!("OpenCode has no skill folder"))?;
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&target, super::CLAUDE_SKILL).await?;
    Ok(())
}

struct Ctx<'a> {
    input: TurnInput,
    sink: &'a mut dyn TurnSink,
    steering: Option<Steering>,
}

impl std::ops::Deref for Ctx<'_> {
    type Target = TurnInput;

    fn deref(&self) -> &TurnInput {
        &self.input
    }
}

impl std::ops::DerefMut for Ctx<'_> {
    fn deref_mut(&mut self) -> &mut TurnInput {
        &mut self.input
    }
}

impl Ctx<'_> {
    fn launch(&self) -> Launch {
        Launch {
            project_id: self.input.project_id.clone(),
            events: self.input.events.clone(),
            tools: self.input.tools.clone(),
            permission_mode: self.input.permission_mode,
        }
    }

    fn checkpoint(
        &mut self,
        keeper: &remote::keep::KeptHandle,
        state: &impl serde::Serialize,
    ) -> Result<()> {
        let state = serde_json::to_value(state)?;
        self.sink.checkpoint(keeper, keeper.start(), &state)
    }

    fn persist_native_session_id(&mut self, id: &str) -> Result<()> {
        self.sink.persist_native_session(id)?;
        self.input.native_session_id = Some(id.to_string());
        Ok(())
    }
}

fn opencode_auth_path() -> Option<PathBuf> {
    let base = system::shell_env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| system::config::home_dir().map(|h| h.join(".local").join("share")))?;
    Some(system::config::test_contained(
        base.join("opencode").join("auth.json"),
    ))
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundProvider {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<PathBuf>,
    #[serde(default)]
    pub removable: bool,
}

struct UserConfig {
    path: Option<PathBuf>,
    value: Value,
    rewritable: bool,
}

fn user_configs() -> (Vec<UserConfig>, Vec<String>) {
    let stock = super::xdg_config_home().join("opencode");
    let custom = system::config::env_path("OPENCODE_CONFIG").map(system::config::test_contained);
    let dir = system::config::env_path("OPENCODE_CONFIG_DIR").map(system::config::test_contained);
    let files = [stock.join("opencode.json"), stock.join("opencode.jsonc")]
        .into_iter()
        .chain(custom)
        .chain(
            dir.into_iter()
                .flat_map(|dir| [dir.join("opencode.json"), dir.join("opencode.jsonc")]),
        );
    let mut layers: Vec<UserConfig> = Vec::new();
    let mut unread = Vec::new();
    for path in files {
        if layers
            .iter()
            .any(|layer| layer.path.as_ref() == Some(&path))
        {
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                unread.push(format!("Could not read {}: {error}", path.display()));
                continue;
            }
        };
        let strict = serde_json::from_str::<Value>(&text).ok();
        let rewritable = strict.is_some();
        match strict.or_else(|| parse_jsonc(&text)) {
            Some(value) => layers.push(UserConfig {
                path: Some(path),
                value,
                rewritable,
            }),
            None => unread.push(format!(
                "{} is not a valid OpenCode config. Fix it, then try again.",
                path.display()
            )),
        }
    }
    if let Some(value) = system::shell_env::var("OPENCODE_CONFIG_CONTENT")
        .and_then(|content| parse_jsonc(&content.to_string_lossy()))
    {
        layers.push(UserConfig {
            path: None,
            value,
            rewritable: false,
        });
    }
    (layers, unread)
}

fn parse_jsonc(text: &str) -> Option<Value> {
    let uncommented = outside_strings(text, |c, rest, out| match c {
        '/' if rest.peek() == Some(&'/') => {
            out.extend(rest.by_ref().find(|c| *c == '\n'));
        }
        '/' if rest.peek() == Some(&'*') => {
            rest.next();
            let mut last = ' ';
            for c in rest.by_ref() {
                if last == '*' && c == '/' {
                    break;
                }
                last = c;
            }
            out.push(' ');
        }
        _ => out.push(c),
    });
    let strict = outside_strings(&uncommented, |c, rest, out| {
        let trailing =
            c == ',' && matches!(rest.clone().find(|c| !c.is_whitespace()), Some('}' | ']'));
        if !trailing {
            out.push(c);
        }
    });
    serde_json::from_str(&strict).ok().filter(Value::is_object)
}

fn outside_strings(
    text: &str,
    mut step: impl FnMut(char, &mut std::iter::Peekable<std::str::Chars>, &mut String),
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' {
            step(c, &mut chars, &mut out);
            continue;
        }
        out.push(c);
        while let Some(c) = chars.next() {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => break,
                _ => {}
            }
        }
    }
    out
}

pub(super) fn env_only_providers(
    integrations: &Value,
    records: &std::collections::BTreeMap<String, crate::local_models::Provider>,
) -> HashSet<String> {
    let (layers, _) = user_configs();
    let endpoints = crate::local_models::read().unwrap_or_default();
    let mut explicit: HashSet<String> = opencode_providers().into_iter().collect();
    for layer in &layers {
        for (group, ..) in CONFIG_GROUPS {
            if let Some(blocks) = layer.value.get(group).and_then(Value::as_object) {
                explicit.extend(blocks.keys().cloned());
            }
        }
    }
    integrations["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|integration| {
            let id = integration["id"].as_str()?;
            if id == "opencode"
                || id.starts_with(crate::model_routes::HOSTED_PROVIDER_PREFIX)
                || records.contains_key(id)
                || endpoints.contains_key(id)
                || explicit.contains(id)
            {
                return None;
            }
            let connections = integration["connections"].as_array()?;
            let env_only = !connections.is_empty()
                && connections
                    .iter()
                    .all(|connection| connection["type"] == "env");
            env_only.then(|| id.to_owned())
        })
        .collect()
}

fn found_providers<'a>(
    catalog: impl IntoIterator<Item = &'a str>,
    integrations: &Value,
) -> Vec<FoundProvider> {
    let (layers, _) = user_configs();
    let records = crate::local_models::providers().unwrap_or_default();
    let endpoints = crate::local_models::read().unwrap_or_default();
    let owned = |id: &str| {
        id == "opencode"
            || id.starts_with(crate::model_routes::HOSTED_PROVIDER_PREFIX)
            || endpoints.contains_key(id)
            || records.contains_key(id)
    };
    let mut gates = json!({});
    for layer in &layers {
        for key in ["enabled_providers", "disabled_providers"] {
            if let Some(list) = layer.value.get(key) {
                gates[key] = list.clone();
            }
        }
    }

    let catalog: HashSet<&str> = catalog.into_iter().collect();
    let skip = |id: &str| owned(id) || !provider_enabled(&gates, id);
    let mut found = std::collections::BTreeMap::new();
    for id in opencode_providers() {
        if !skip(&id) {
            add_source(&mut found, &id, "auth");
        }
    }
    for layer in &layers {
        for (group, base_url, package) in CONFIG_GROUPS {
            let blocks = layer.value.get(group).and_then(Value::as_object);
            for (id, block) in blocks.into_iter().flatten().filter(|(id, _)| !skip(id)) {
                let entry = add_source(&mut found, id, "config");
                let text = |pointer| block.pointer(pointer).and_then(Value::as_str);
                if let Some(name) = text("/name") {
                    entry.name = Some(name.to_owned());
                }
                if let Some(url) = text(base_url) {
                    entry.base_url = Some(url.to_owned());
                }
                if let Some(npm) = text(package) {
                    entry.npm = Some(npm.to_owned());
                }
                if let Some(env) = block.get("env").and_then(Value::as_array) {
                    entry.env = env
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
                if entry.config_path.is_none() {
                    entry.config_path.clone_from(&layer.path);
                }
                entry.removable &= layer.rewritable;
            }
        }
    }
    for id in catalog {
        if !skip(id) && !found.contains_key(id) {
            add_source(&mut found, id, "catalog").removable = false;
        }
    }
    if integrations.is_null() {
        found.values_mut().for_each(|entry| entry.removable = false);
    }
    found.into_values().collect()
}

const CONFIG_GROUPS: [(&str, &str, &str); 2] = [
    ("provider", "/options/baseURL", "/npm"),
    ("providers", "/settings/baseURL", "/package"),
];

pub fn is_found_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id != "opencode"
        && !id.contains('/')
        && !id.chars().any(char::is_control)
}

fn add_source<'a>(
    found: &'a mut std::collections::BTreeMap<String, FoundProvider>,
    id: &str,
    source: &'static str,
) -> &'a mut FoundProvider {
    let entry = found.entry(id.to_owned()).or_insert_with(|| FoundProvider {
        id: id.to_owned(),
        name: None,
        base_url: None,
        npm: None,
        env: Vec::new(),
        sources: Vec::new(),
        config_path: None,
        removable: true,
    });
    if !entry.sources.iter().any(|existing| existing == source) {
        entry.sources.push(source.to_owned());
    }
    entry
}

pub fn delete_found_provider(id: &str) -> Result<()> {
    static REWRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = REWRITE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (layers, unread) = user_configs();
    if let Some(problem) = unread.into_iter().next() {
        return Err(anyhow!("{problem}"));
    }
    let found = found_providers([], &Value::Null)
        .into_iter()
        .find(|found| found.id == id)
        .ok_or_else(|| FoundProviderGone(id.to_owned()))?;
    let defines = |config: &Value| {
        CONFIG_GROUPS.iter().any(|(group, ..)| {
            config
                .get(group)
                .and_then(|blocks| blocks.get(id))
                .is_some()
        })
    };
    let layers: Vec<_> = layers
        .into_iter()
        .filter(|layer| defines(&layer.value))
        .collect();
    for layer in &layers {
        if layer.rewritable {
            continue;
        }
        return Err(match &layer.path {
            Some(path) => anyhow!(
                "OpenResearch can't edit {} because it has comments. Remove the `{id}` provider there, then re-check OpenCode.",
                path.display()
            ),
            None => anyhow!(
                "`OPENCODE_CONFIG_CONTENT` in your environment sets up {id}. Remove it there, or turn this provider off."
            ),
        });
    }
    for path in layers.iter().filter_map(|layer| layer.path.as_ref()) {
        rewrite_json(path, None, |config| {
            for (group, ..) in CONFIG_GROUPS {
                if let Some(blocks) = config.get_mut(group).and_then(Value::as_object_mut) {
                    blocks.retain(|key, _| key != id);
                }
            }
        })?;
    }
    if found.sources.iter().any(|source| source == "auth") {
        native_store::opencode_database::sign_out_everywhere(
            &native_store::opencode_db(NativeStore::Isolated),
            &native_store::opencode_db(NativeStore::Legacy),
            id,
        )?;
        if let Some(path) =
            opencode_auth_path().filter(|_| auth_json_providers().iter().any(|p| p == id))
        {
            rewrite_json(&path, Some(0o600), |auth| {
                if let Some(auth) = auth.as_object_mut() {
                    auth.retain(|key, _| key != id);
                }
            })?;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct FoundProviderGone(String);

impl std::fmt::Display for FoundProviderGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "OpenResearch can't find where your OpenCode sets up {}. Remove it in OpenCode, or turn this provider off.",
            self.0
        )
    }
}

impl std::error::Error for FoundProviderGone {}

fn rewrite_json(path: &Path, mode: Option<u32>, change: impl FnOnce(&mut Value)) -> Result<()> {
    let path = std::fs::canonicalize(path)
        .map_err(|error| anyhow!("Could not read {}: {error}", path.display()))?;
    let text = std::fs::read_to_string(&path)
        .map_err(|error| anyhow!("Could not read {}: {error}", path.display()))?;
    let mut value: Value = serde_json::from_str(&text).map_err(|error| {
        anyhow!(
            "{} is not valid JSON ({error}). Fix it, then try again.",
            path.display()
        )
    })?;
    change(&mut value);
    let mut bytes = serde_json::to_vec_pretty(&value)?;
    bytes.push(b'\n');
    system::atomic_write_with_mode(&path, &bytes, mode)
        .map_err(|error| anyhow!("Could not write {}: {error}", path.display()))
}

fn snapshot_config() -> (Value, bool) {
    let (connections, connections_err) = match crate::local_models::read() {
        Ok(connections) => (connections, false),
        Err(_) => (Default::default(), true),
    };
    let mut unresolved = connections_err;
    let mut config = if let Some(content) = system::shell_env::var("OPENCODE_CONFIG_CONTENT") {
        let parsed = serde_json::from_str::<Value>(&content.to_string_lossy());
        unresolved |= parsed.is_err();
        parsed.unwrap_or(Value::Null)
    } else if !connections.is_empty() {
        json!({})
    } else if let Some(custom) = system::shell_env::var("OPENCODE_CONFIG") {
        let path = system::config::test_contained(PathBuf::from(custom));
        let parsed = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        unresolved |= path.exists() && parsed.is_none();
        parsed.unwrap_or(Value::Null)
    } else {
        let dir = system::shell_env::var("OPENCODE_CONFIG_DIR")
            .map(|dir| system::config::test_contained(dir.into()))
            .unwrap_or_else(|| super::xdg_config_home().join("opencode"));
        let json = dir.join("opencode.json");
        let parsed = std::fs::read_to_string(&json)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        unresolved |= dir.join("opencode.jsonc").exists() || (json.exists() && parsed.is_none());
        parsed.unwrap_or(Value::Null)
    };
    if !connections.is_empty() && config.is_object() {
        let _ = crate::local_models::merge_config(&mut config, &connections, None);
    }
    (config, unresolved)
}

fn opencode_providers() -> Vec<String> {
    let mut ids = auth_json_providers();
    let db = native_store::opencode_db(NativeStore::Legacy);
    match native_store::opencode_database::credential_integrations(&db) {
        Ok(found) => ids.extend(found),
        Err(error) => eprintln!(
            "orx up: could not read OpenCode's sign-ins in {}: {error:#}",
            db.display()
        ),
    }
    ids.sort();
    ids.dedup();
    ids
}

fn auth_json_providers() -> Vec<String> {
    let Some(auth) = opencode_auth_path().and_then(read_json) else {
        return Vec::new();
    };
    match auth.as_object() {
        Some(map) => map.keys().cloned().collect(),
        None => Vec::new(),
    }
}

fn model_provider(id: &str) -> &str {
    id.split_once('/').map_or(id, |(provider, _)| provider)
}

fn local_providers(config: &Value) -> Vec<(&str, &Value)> {
    config
        .get("provider")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(id, provider)| {
            provider_enabled(config, id)
                && provider
                    .pointer("/options/baseURL")
                    .and_then(Value::as_str)
                    .is_some_and(is_loopback_url)
        })
        .map(|(id, provider)| (id.as_str(), provider))
        .collect()
}

fn provider_enabled(config: &Value, id: &str) -> bool {
    let contains = |key| {
        config.get(key).and_then(Value::as_array).map(|providers| {
            providers
                .iter()
                .any(|provider| provider.as_str() == Some(id))
        })
    };
    contains("enabled_providers").unwrap_or(true)
        && !contains("disabled_providers").unwrap_or(false)
}

fn selected_generation_model(model: Option<&str>) -> Result<&str> {
    model
        .filter(|model| !model.trim().is_empty())
        .ok_or_else(|| anyhow!("Select an OpenCode model before generating text."))
}

fn opencode_variant(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
}

pub fn to_wire_part(part: &Value) -> Option<WirePart> {
    let id = part.get("id")?.as_str()?.to_string();
    let kind = part.get("type")?.as_str()?;
    match kind {
        "text" | "reasoning" => Some(WirePart {
            id,
            kind: kind.into(),
            text: part.get("text").and_then(Value::as_str).map(str::to_string),
            tool: None,
            state: None,
            prompt: None,
            phase: None,
            children: Vec::new(),
            orx: None,
            sent_at: None,
        }),
        "tool" => {
            let state = part.get("state");
            Some(WirePart {
                id,
                kind: "tool".into(),
                text: None,
                tool: part.get("tool").and_then(Value::as_str).map(str::to_string),
                state: Some(WireToolState {
                    status: state
                        .and_then(|s| s.get("status"))
                        .and_then(Value::as_str)
                        .unwrap_or("running")
                        .into(),
                    input: state.and_then(|s| s.get("input")).cloned(),
                    output: state
                        .and_then(|s| s.get("output"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    error: state
                        .and_then(|s| s.get("error"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    title: state
                        .and_then(|s| s.get("title"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }),
                prompt: None,
                phase: None,
                children: Vec::new(),
                orx: None,
                sent_at: None,
            })
        }
        _ => None,
    }
}

fn submitted_answers(answers: &[String], note: Option<&String>) -> Vec<String> {
    answers
        .iter()
        .chain(note.filter(|note| !note.trim().is_empty()))
        .cloned()
        .collect()
}

async fn reply_inline(
    session: &SessionRef,
    prompt: &WirePrompt,
    answer: &PromptAnswer,
) -> Result<()> {
    // The reply only lands if the turn is still paused waiting for it. If the
    // turn already ended (errored / interrupted), serve may still accept the
    // POST but no one is consuming the resumed stream, so the reply would be
    // lost and the card would falsely mark answered.
    if !session.events.is_busy().await {
        session.events.resolve_zombie_prompt(&answer.prompt_id);
        return Err(anyhow!(
            "this turn is no longer running — its prompt can't be answered"
        ));
    }
    let endpoint = host()
        .endpoint_for(&session.session_id)
        .await
        .ok_or_else(|| anyhow!("OpenCode serve is not running"))?;
    v2::reply(session, &endpoint, prompt, answer).await
}

fn opencode_agent(plan_mode: bool) -> &'static str {
    if plan_mode {
        "plan"
    } else {
        "build"
    }
}

fn opencode_auto_approve(mode: Option<PermissionMode>) -> bool {
    matches!(mode, Some(PermissionMode::Bypass))
}

fn plan_exit_transition(prompt: &WirePrompt, answer: &PromptAnswer) -> Option<bool> {
    prompt.plan_exit.then(|| {
        !answer
            .answers
            .iter()
            .any(|choice| choice.eq_ignore_ascii_case("yes"))
    })
}

async fn ensure_runtime(
    ctx: &mut Ctx<'_>,
    store: NativeStore,
    binary: crate::opencode::host::ResolvedBinary,
    database: PathBuf,
) -> Result<crate::opencode::host::AgentStatus> {
    let launch = ctx.launch();
    let session = ctx.session_id.clone();
    let model = ctx.model.clone();
    let (sender, mut progress) = tokio::sync::watch::channel("Preparing OpenCode".to_string());
    let setup = host().ensure(
        &launch,
        &session,
        model.as_deref(),
        crate::opencode::host::ResolvedRuntime {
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
                ctx.sink.upsert(part);
                ctx.sink.save()?;
            }
        }
    };
    if let Some(state) = ctx
        .sink
        .parts()
        .iter_mut()
        .find(|part| part.id == "opencode-setup")
        .and_then(|part| part.state.as_mut())
    {
        state.status = if result.is_ok() { "completed" } else { "error" }.into();
        state.error = result.as_ref().err().map(ToString::to_string);
    }
    ctx.sink.save()?;
    result
}

async fn run_turn(ctx: &mut Ctx<'_>) -> Result<()> {
    let _in_use = super::managed::OPENCODE_IN_USE.read().await;
    host().release_resume(&ctx.session_id).await;
    if let Some(resume) = ctx.resume.take() {
        return v2::resume_turn(ctx, resume).await;
    }
    ctx.sink.resolve_stale_prompts()?;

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
        if let Some(recovery) = ctx.sink.recovery_context("OpenCode")? {
            ctx.text = format!("{recovery}\n\n{}", ctx.text);
        }
        ctx.native_session_id = None;
    }

    let binary = crate::opencode::host::resolve_binary().await?;
    let database = match native_session {
        Some(session) => session.path,
        None => native_store::prepare_opencode(store)?,
    };
    v2::run_turn(ctx, store, binary, database).await
}

fn opencode_native_usage(tokens: &Value) -> TokenCounts {
    let field = |name| tokens.get(name).and_then(Value::as_u64);
    let cache_read_tokens = tokens.pointer("/cache/read").and_then(Value::as_u64);
    let cache_write_tokens = tokens.pointer("/cache/write").and_then(Value::as_u64);
    let reasoning_tokens = field("reasoning");
    TokenCounts {
        input_tokens: field("input").and_then(|input| {
            input
                .checked_add(cache_read_tokens?)
                .and_then(|n| n.checked_add(cache_write_tokens?))
        }),
        output_tokens: field("output").and_then(|output| output.checked_add(reasoning_tokens?)),
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
    }
}

fn opencode_cost(value: &Value) -> Option<f64> {
    value.get("cost").and_then(Value::as_f64)
}

fn opencode_used_tokens(tokens: Option<&Value>) -> Option<u64> {
    let tokens = tokens?;
    let field = |v: &Value, name: &str| v.get(name).and_then(Value::as_u64).unwrap_or(0);
    let cache = tokens.get("cache").unwrap_or(&Value::Null);
    let total = field(tokens, "input")
        + field(tokens, "output")
        + field(tokens, "reasoning")
        + field(cache, "read")
        + field(cache, "write");
    (total > 0).then_some(total)
}

fn surface_card(ctx: &mut Ctx<'_>, card: WirePrompt) {
    let part_id = card
        .native_id
        .clone()
        .unwrap_or_else(|| format!("prompt-{}", ctx.sink.parts().len()));
    ctx.sink.upsert(WirePart::prompt(part_id, card));
}
