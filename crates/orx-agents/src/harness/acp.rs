use orx_system::usage::TokenUsage;

use std::collections::HashMap;

use serde_json::Value;

use super::options::OptionChoice;

use super::{HarnessInfo, HarnessOptions};

use crate::acp::Definition;

pub mod auth;

pub const SESSION_SKILLS_DIR: &str = ".agents/skills";

pub const CAPS: crate::api::Caps = crate::api::Caps {
    chat: true,
    steering: false,
    resume: true,
    compaction: false,
    one_shot_honours_model: true,
    runs_without_tools: false,
    acp: true,
    forks_native_session: false,
    plan_by_permission: false,
    plan_exit_resets: false,
    clear_model_resets_thread: false,
    model_catalog: false,
    bypass_needs_consent: false,
    compaction_needs_model: false,
};

pub static DISCOVERY_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub fn approval_options() -> HarnessOptions {
    HarnessOptions {
        permission_modes: vec![
            OptionChoice::described("ask", "Ask", "Ask before actions that need approval"),
            OptionChoice::described(
                "auto-approve",
                "Full access",
                "Approve each request without asking, except ones that can only be allowed permanently",
            ),
        ],
        default_permission_mode: Some("ask"),
        ..HarnessOptions::none()
    }
}

pub struct Acp(pub Definition);

impl Acp {
    pub fn detection(&self) -> HarnessInfo {
        let mut info = HarnessInfo::new(&self.0.id, &self.0.name);
        info.bin_path = crate::acp::executable_path(&self.0.executable)
            .map(|path| path.to_string_lossy().into_owned());
        info.installed = info.bin_path.is_some();
        info.managed = info
            .bin_path
            .as_deref()
            .is_some_and(|bin| super::managed::version_of(std::path::Path::new(bin)).is_some());
        if let Some(preset) = crate::acp::presets().into_iter().find(|preset| {
            preset.launch.id == self.0.id
                || (std::path::Path::new(&self.0.executable)
                    .file_name()
                    .is_some_and(|name| name == preset.launch.executable.as_str())
                    && self.0.arguments == preset.launch.arguments)
        }) {
            info.setup_url = Some(preset.setup_url);
            info.needs_connection_adapter = preset.needs_connection_adapter;
            info.logo = Some(preset.launch.executable.clone());
            let native_installed = match preset.launch.executable.as_str() {
                "pi-acp" => crate::acp::executable_path("pi").is_some(),
                "zcode-acp-server" => {
                    crate::acp::executable_path("zcode").is_some()
                        || crate::config::home_dir()
                            .is_some_and(|home| home.join("Applications/ZCode.app").is_dir())
                        || std::path::Path::new("/Applications/ZCode.app").is_dir()
                        || crate::config::data_local_dir()
                            .is_some_and(|home| home.join("Programs/ZCode/ZCode.exe").is_file())
                }
                _ => false,
            };
            info.adapter_missing = !info.installed && native_installed;
            info.installed |= native_installed;
        }
        info
    }
}

pub fn current_model(configuration: &Value) -> Option<&str> {
    configuration["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|o| o["category"] == "model"))
        .and_then(|o| o["currentValue"].as_str())
        .or_else(|| configuration["models"]["currentModelId"].as_str())
        .filter(|id| crate::harness::concrete_model(id))
}

pub fn advertised_models(configuration: &Value) -> Vec<super::ModelInfo> {
    fn choices(options: &Value, models: &mut Vec<super::ModelInfo>, current: Option<&str>) {
        for option in options.as_array().into_iter().flatten() {
            if option["options"].is_array() {
                choices(&option["options"], models, current);
            } else if let (Some(id), Some(name)) =
                (option["value"].as_str(), option["name"].as_str())
            {
                if !crate::harness::concrete_model(id) {
                    continue;
                }
                let normalized = |name: &str| {
                    name.chars()
                        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
                        .flat_map(char::to_lowercase)
                        .collect::<String>()
                };
                if let Some(model) = models.iter_mut().find(|model| {
                    normalized(model.display_name.as_deref().unwrap_or(&model.id))
                        == normalized(name)
                }) {
                    if Some(id) == current {
                        model.id = id.to_string();
                    }
                    continue;
                }
                models.push(
                    super::ModelInfo::new(id)
                        .with_label(Some(name), option["description"].as_str()),
                );
            }
        }
    }
    if let Some(options) = configuration["configOptions"].as_array() {
        let mut models = Vec::new();
        for option in options
            .iter()
            .filter(|option| option["category"] == "model" && option["type"] == "select")
        {
            choices(
                &option["options"],
                &mut models,
                current_model(configuration),
            );
        }
        return models;
    }
    configuration["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["modelId"].as_str()?;
            if !crate::harness::concrete_model(id) {
                return None;
            }
            Some(
                super::ModelInfo::new(id)
                    .with_label(model["name"].as_str(), model["description"].as_str()),
            )
        })
        .collect()
}

pub fn native_counters(
    usage: &Value,
    cache_read: &str,
    reasoning: Option<u64>,
) -> Option<TokenUsage> {
    let cache_read = usage[cache_read].as_u64();
    let cache_write = usage["cachedWriteTokens"].as_u64();
    let tokens = TokenUsage {
        input_tokens: Some(
            usage["inputTokens"]
                .as_u64()?
                .checked_add(cache_read.unwrap_or(0))?
                .checked_add(cache_write.unwrap_or(0))?,
        ),
        output_tokens: Some(usage["outputTokens"].as_u64()?),
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        reasoning_tokens: reasoning,
    };
    (tokens.total()? == usage["totalTokens"].as_u64()? && tokens.validate().is_ok())
        .then_some(tokens)
}

pub fn prompt_token_usage(
    agent: &Value,
    result: &Value,
    restored: bool,
) -> Option<Vec<(Option<String>, TokenUsage, bool)>> {
    let claude = match (agent["name"].as_str()?, agent["version"].as_str()?) {
        ("@agentclientprotocol/codex-acp", "2.6.0") => false,
        ("@agentclientprotocol/claude-agent-acp", "0.101.0") => true,
        _ => return None,
    };
    let usage = &result["usage"];
    let main = native_counters(usage, "cachedReadTokens", usage["thoughtTokens"].as_u64())?;
    if !claude {
        return Some(vec![(None, main, true)]);
    }
    let native = result["_meta"]["quota"]["model_usage"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let rows: Vec<_> = native
        .iter()
        .filter_map(|row| {
            let tokens = native_counters(&row["token_count"], "cachedInputTokens", None)?;
            Some((row["model"].as_str().map(str::to_owned), tokens))
        })
        .collect();
    let covers = |counter: fn(&TokenUsage) -> Option<u64>| {
        rows.iter()
            .try_fold(0u64, |sum, (_, row)| sum.checked_add(counter(row)?))
            >= counter(&main)
    };
    let cover_main = !rows.is_empty()
        && covers(|tokens| tokens.input_tokens)
        && covers(|tokens| tokens.output_tokens)
        && covers(|tokens| tokens.cache_read_tokens)
        && covers(|tokens| tokens.cache_write_tokens);
    if !cover_main {
        return Some(vec![(None, main, false)]);
    }
    let complete = !restored && rows.len() == native.len();
    Some(
        rows.into_iter()
            .map(|(model, tokens)| (model, tokens, complete))
            .collect(),
    )
}

pub fn usage_cost(cost: &Value) -> Option<orx_system::usage::Cost> {
    orx_system::usage::Cost::of(cost["amount"].as_f64()?, cost["currency"].as_str()?)
}

pub fn permission_input(tool: &Value) -> Option<Value> {
    if let Some(input) = tool.get("rawInput").filter(|input| input.is_object()) {
        return Some(input.clone());
    }
    tool["content"].as_array()?.iter().find_map(|item| {
        let text = item["content"]["text"].as_str()?;
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
    })
}

pub fn tool_output(tool: &Value, terminals: &HashMap<String, String>) -> Option<String> {
    if let Some(content) = tool["content"].as_array() {
        let rendered = content
            .iter()
            .filter_map(|item| match item["type"].as_str() {
                Some("content") => item["content"]["text"].as_str().map(str::to_owned),
                Some("terminal") => terminals.get(item["terminalId"].as_str()?).cloned(),
                Some("diff") => {
                    let path = item["path"].as_str()?;
                    let old = item["oldText"].as_str().unwrap_or("");
                    let new = item["newText"].as_str()?;
                    Some(format!(
                        "--- {path}\n+++ {path}\n{}{}",
                        old.lines()
                            .map(|line| format!("-{line}\n"))
                            .collect::<String>(),
                        new.lines()
                            .map(|line| format!("+{line}\n"))
                            .collect::<String>()
                    ))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        if !rendered.is_empty() {
            return Some(rendered);
        }
    }
    tool.get("rawOutput").map(|value| {
        value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string())
    })
}
