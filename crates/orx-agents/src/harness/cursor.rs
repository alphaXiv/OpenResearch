use crate::api::{AgentSpec, Caps, SkillLayout};

use std::path::{Path, PathBuf};

use std::process::Stdio;

use std::time::Duration;

use serde_json::Value;

use tokio::io::AsyncWriteExt;

use tokio::process::Command;

use super::detect::{
    api_key, nonempty_str, read_json, resolve_symlinks, title_case, HarnessAuthState, HarnessInfo,
    ModelInfo,
};

use super::options::{HarnessOptions, OptionChoice, PlanActivation, REASONING_DEFAULT_ID};

use super::{OneShot, OneShotQuality, TURN_WATCHDOG};

use crate::error::{anyhow, Result};

use crate::harness::api::{WirePart, WirePrompt};

use crate::native_store::{self, NativeStore};

use crate::opencode::PLAYBOOK_REL;

use crate::shell_env::installs;

use crate::shell_env::prepare_env;

pub const CURSOR_REINSTALL: &str = "Reinstall it from cursor.com/install";

pub const AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);

pub const MODELS_TIMEOUT: Duration = Duration::from_secs(15);

pub struct Cursor;

impl Cursor {
    pub fn spec(&self) -> &'static AgentSpec {
        static SPEC: std::sync::LazyLock<AgentSpec> = std::sync::LazyLock::new(|| AgentSpec {
            id: "cursor",
            name: "Cursor",
            caps: Caps {
                chat: true,
                steering: false,
                resume: true,
                compaction: true,
                one_shot_honours_model: true,
                runs_without_tools: false,
                acp: false,
                forks_native_session: false,
                plan_by_permission: false,
                plan_exit_resets: false,
                clear_model_resets_thread: false,
                model_catalog: false,
                bypass_needs_consent: false,
                compaction_needs_model: false,
            },
            options: HarnessOptions::none().with_permission_choices(
                vec![
                    OptionChoice::described(
                        "ask",
                        "Ask",
                        "Answer questions without changing files",
                    ),
                    OptionChoice::described(
                        "auto",
                        "Auto",
                        "Allow commands unless explicitly denied",
                    ),
                    OptionChoice::described(
                        "full-access",
                        "Full access",
                        "Allow commands and disable the sandbox",
                    ),
                ],
                "auto",
                PlanActivation::Command,
            ),
            skills: SkillLayout {
                shim: Some(super::CLAUDE_SKILL),
                session_dir: Some(".cursor/skills"),
            },
        });
        &SPEC
    }
}

impl Cursor {
    pub async fn detect_at(&self, snapshot: bool) -> Option<HarnessInfo> {
        let mut info = HarnessInfo::new(self.spec().id, self.spec().name);
        let mut spec = None;
        if snapshot {
            super::detect::record_selected(
                &mut info,
                true,
                "cursor",
                find_cursor,
                find_cursor_working(),
            )
            .await;
        } else {
            let mut candidates: Option<Vec<PathBuf>> = None;
            let shim_pick = if super::managed::installed("cursor").is_some() {
                None
            } else {
                super::detect::remembered_bin("cursor")
                    .and_then(|b| bundled_launch(&b).map(|l| (b, l)))
                    .or_else(|| {
                        let discovered = cursor_candidates();
                        let pick = super::detect::selected_bin("cursor", discovered.clone())
                            .and_then(|b| bundled_launch(&b).map(|l| (b, l)))
                            .or_else(|| {
                                discovered
                                    .iter()
                                    .find_map(|c| bundled_launch(c).map(|l| (c.clone(), l)))
                            });
                        candidates = Some(discovered);
                        pick
                    })
            };
            let (selected, probes) = match shim_pick {
                Some((bin, launch)) => {
                    super::detect::remember_selected("cursor", &bin);
                    let probes = cursor_spec_probes(bin.clone()).await;
                    (
                        Some((bin, super::detect::BinProbe::Answered(launch.version))),
                        Some(probes),
                    )
                }
                None => {
                    super::detect::select_and_speculate(
                        "cursor",
                        candidates.unwrap_or_else(cursor_candidates),
                        None,
                        cursor_spec_probes,
                    )
                    .await
                }
            };
            if let Some((bin, probe)) = selected {
                info.record_bin(&bin, probe);
            }
            spec = probes;
        }
        let (status, models) = spec.unzip();
        let models = models.flatten();
        if info.installed && !info.install_broken {
            apply_auth(&mut info, status.and_then(Result::ok));
            if info.auth_state == HarnessAuthState::Unknown {
                info.cursor_status_error = status.and_then(Result::err);
            }
        }

        info.agent_ready = info.ready();
        if info.agent_ready {
            if models.is_none() && !snapshot {
                info.agent_note = Some(
                    "Could not load Cursor models. Re-check this agent or update Cursor."
                        .to_string(),
                );
            }
            let (models, default) = models.unwrap_or_default();
            info.configured_model =
                read_json(native_store::cursor_home(NativeStore::Legacy).join("cli-config.json"))
                    .as_ref()
                    .and_then(cursor_configured_model)
                    .or(default);
            info = info.with_models(models);
        } else if info.install_broken {
            info.agent_note = Some(info.broken_note(CURSOR_REINSTALL));
        } else if info.installed {
            info.agent_note =
                Some("Sign in with `agent login`, then re-check this agent.".to_string());
        } else {
            info.agent_note = Some(
                "Install Cursor CLI with `curl https://cursor.com/install -fsS | bash`, then sign in with `agent login`."
                    .to_string(),
            );
        }
        Some(info)
    }
}

pub fn cursor_candidates() -> Vec<PathBuf> {
    let own = || {
        cfg!(windows)
            .then(crate::config::data_local_dir)
            .flatten()
            .map(|dir| dir.join("cursor-agent"))
    };
    let cursor_agents = installs("cursor-agent", own());
    let agents = installs("agent", own());
    let canon = |dir: &Path| crate::paths::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let homes: std::collections::HashSet<PathBuf> = cursor_agents
        .iter()
        .filter_map(|path| path.parent())
        .map(canon)
        .collect();
    cursor_agents
        .into_iter()
        .chain(agents.into_iter().filter(|path| {
            looks_like_cursor(path)
                && !path
                    .parent()
                    .map(canon)
                    .is_some_and(|dir| homes.contains(&dir))
        }))
        .map(resolve_symlinks)
        .collect()
}

pub fn find_cursor() -> Option<PathBuf> {
    super::detect::selected_bin("cursor", cursor_candidates())
}

pub async fn find_cursor_working() -> Option<(PathBuf, super::detect::BinProbe)> {
    super::detect::select_working("cursor", cursor_candidates(), None).await
}

pub fn looks_like_cursor(path: &Path) -> bool {
    let mentions_cursor = |p: &Path| p.to_string_lossy().to_ascii_lowercase().contains("cursor");
    mentions_cursor(path)
        || crate::paths::canonicalize(path).is_ok_and(|real| mentions_cursor(&real))
}

pub struct BundledLaunch {
    node: PathBuf,
    index: PathBuf,
    version: Option<String>,
}

pub fn bundled_launch(bin: &Path) -> Option<BundledLaunch> {
    if bin
        .extension()
        .and_then(|e| e.to_str())
        .is_none_or(|e| !e.eq_ignore_ascii_case("cmd"))
    {
        return None;
    }
    let dir = bin.parent()?;
    let node = dir.join("node.exe");
    let index = dir.join("index.js");
    if node.exists() && index.exists() {
        return Some(BundledLaunch {
            node,
            index,
            version: None,
        });
    }
    let best = std::fs::read_dir(dir.join("versions"))
        .ok()?
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            version_dir_key(&name).map(|key| (key, name, entry.path()))
        })
        .max_by_key(|(key, _, _)| *key)?;
    let node = best.2.join("node.exe");
    let index = best.2.join("index.js");
    (node.exists() && index.exists()).then_some(BundledLaunch {
        node,
        index,
        version: Some(best.1),
    })
}

pub fn version_dir_key(name: &str) -> Option<(u64, u64)> {
    let (head, hash) = name.rsplit_once('-')?;
    if hash.is_empty()
        || !hash
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return None;
    }
    let mut parts = head.split('-');
    let mut date = parts.next()?.split('.');
    let y: u64 = date.next()?.parse().ok()?;
    let m: u64 = date.next()?.parse().ok()?;
    let d: u64 = date.next()?.parse().ok()?;
    if date.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let time: u64 = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(h), Some(mi), Some(s), None) => format!("{h}{mi}{s}").parse().ok()?,
        (None, None, None, None) => 0,
        _ => return None,
    };
    Some((y * 10000 + m * 100 + d, time))
}

pub fn cursor_command(bin: &Path) -> Command {
    if let Some(launch) = bundled_launch(bin) {
        let mut cmd = crate::process::tokio_command(launch.node);
        cmd.arg(launch.index);
        if let Some(name) = bin.file_name() {
            cmd.env("CURSOR_INVOKED_AS", name);
        }
        if let Some(local) = crate::config::data_local_dir() {
            cmd.env("NODE_COMPILE_CACHE", local.join("cursor-compile-cache"));
        }
        return cmd;
    }
    crate::process::tokio_command(bin)
}

pub async fn cursor_status(bin: &Path) -> Result<bool, CursorStatusError> {
    let value = cursor_command_json(bin, &["status", "--format", "json"]).await?;
    value
        .get("isAuthenticated")
        .and_then(Value::as_bool)
        .or_else(|| {
            value
                .get("status")
                .and_then(Value::as_str)
                .map(|status| status.eq_ignore_ascii_case("authenticated"))
        })
        .ok_or(CursorStatusError::MissingVerdict)
}

pub fn apply_auth(info: &mut HarnessInfo, logged_in: Option<bool>) {
    let api = api_key("CURSOR_API_KEY");
    if api.is_some() {
        info.authenticated = true;
        info.auth_state = HarnessAuthState::Ready;
        info.auth_method = Some("apiKey");
    } else if logged_in == Some(true) {
        info.authenticated = true;
        info.auth_state = HarnessAuthState::Ready;
        info.auth_method = Some("oauth");
    } else if logged_in == Some(false) && info.installed && !info.install_broken {
        info.auth_state = HarnessAuthState::NeedsLogin;
    }

    let cfg = read_json(native_store::cursor_home(NativeStore::Legacy).join("cli-config.json"));
    info.account = cfg
        .as_ref()
        .and_then(|cfg| cfg.get("authInfo"))
        .and_then(|auth| nonempty_str(auth, "email"));
}

pub async fn account_details(bin: &Path) -> Option<Value> {
    cursor_command_json(bin, &["about", "--format", "json"])
        .await
        .ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorStatusError {
    Timeout,
    Process,
    UnsuccessfulExit,
    InvalidJson,
    MissingVerdict,
}

impl CursorStatusError {
    pub const ALL: [Self; 5] = [
        Self::Timeout,
        Self::Process,
        Self::UnsuccessfulExit,
        Self::InvalidJson,
        Self::MissingVerdict,
    ];

    pub fn excerpt(self) -> &'static str {
        match self {
            Self::Timeout => "Cursor status probe timed out",
            Self::Process => "Cursor status process could not run",
            Self::UnsuccessfulExit => "Cursor status exited without a usable response",
            Self::InvalidJson => "Cursor status did not return JSON",
            Self::MissingVerdict => "Cursor status response had no login verdict",
        }
    }
}

pub async fn cursor_command_json(bin: &Path, args: &[&str]) -> Result<Value, CursorStatusError> {
    let mut cmd = cursor_command(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let out = super::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT)
        .await
        .ok_or(CursorStatusError::Timeout)?
        .map_err(|_| CursorStatusError::Process)?;
    serde_json::from_slice(&out.stdout).map_err(|_| {
        if out.status.success() {
            CursorStatusError::InvalidJson
        } else {
            CursorStatusError::UnsuccessfulExit
        }
    })
}

pub async fn cursor_spec_probes(
    bin: PathBuf,
) -> (
    Result<bool, CursorStatusError>,
    Option<(Vec<ModelInfo>, Option<String>)>,
) {
    let status_probe = || super::detect::timed_probe("cursor", "status", cursor_status(&bin));
    if api_key("CURSOR_API_KEY").is_some() {
        let (status, models) = tokio::join!(
            status_probe(),
            super::detect::timed_probe("cursor", "models", cursor_model_list(bin.clone())),
        );
        return (status, models);
    }
    let status = status_probe().await;
    let models = if status == Ok(true) {
        super::detect::timed_probe("cursor", "models", cursor_model_list(bin.clone())).await
    } else {
        None
    };
    (status, models)
}

pub fn cursor_configured_model(config: &Value) -> Option<String> {
    config["model"]["displayModelId"]
        .as_str()
        .filter(|model| super::concrete_model(model))
        .or_else(|| {
            config["model"]["modelId"]
                .as_str()
                .filter(|model| super::concrete_model(model))
        })
        .map(str::to_owned)
}

pub async fn cursor_model_list(bin: PathBuf) -> Option<(Vec<ModelInfo>, Option<String>)> {
    let mut cmd = cursor_command(&bin);
    cmd.args(["models"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let out = super::detect::detect_spawn_output_timed(cmd, MODELS_TIMEOUT)
        .await?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let parsed = parse_cursor_model_list(&text);
    let default = text.lines().find_map(|line| {
        let (id, label) = line.trim().split_once(" - ")?;
        (label.ends_with(" (current, default)")
            || label.ends_with(" (current)")
            || label.ends_with(" (default)"))
        .then(|| id.to_string())
    });
    (!parsed.is_empty()).then_some((parsed, default))
}

pub fn parse_cursor_model_list(text: &str) -> Vec<ModelInfo> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (id, label) = line.split_once(" - ").unwrap_or((line, ""));
            if id.is_empty()
                || id == REASONING_DEFAULT_ID
                || !id.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '-' | '_' | '.' | '[' | ']' | '=' | ',')
                })
            {
                return None;
            }
            let label = [" (current, default)", " (current)", " (default)"]
                .iter()
                .find_map(|suffix| label.strip_suffix(suffix))
                .unwrap_or(label);
            Some(ModelInfo::new(id).with_label((!label.is_empty()).then_some(label), None))
        })
        .collect()
}

pub fn cursor_cli_error(stderr: &str) -> Option<String> {
    let line = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let detail = line
        .strip_prefix("ActionRequiredError:")
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(line);
    Some(detail.to_string())
}

pub fn read_log_tail(path: &Path, max: usize) -> String {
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

pub fn cursor_exit_detail(status: impl std::fmt::Debug, log: &Path) -> String {
    let tail = read_log_tail(log, 8 * 1024);
    cursor_cli_error(&tail).unwrap_or_else(|| {
        format!(
            "Cursor ended without a result ({status:?}); see {}",
            log.display()
        )
    })
}

pub async fn cursor_one_shot(bin: &Path, request: OneShot<'_>) -> Result<String> {
    let message = format!("{}\n\n{}", request.system, request.prompt);
    let mut cmd = crate::process::tokio_command(bin);
    cmd.args([
        "--print",
        "--output-format",
        "text",
        "--mode",
        "ask",
        "--trust",
    ]);
    if let Some(model) = request.model.filter(|model| !model.is_empty()) {
        cmd.args(["--model", model]);
    } else if matches!(request.quality, OneShotQuality::Cheap) {
        cmd.args(["--model", "auto"]);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .current_dir(std::env::temp_dir());
    prepare_env(&mut cmd);
    let cursor_home =
        tokio::task::spawn_blocking(|| native_store::prepare_cursor(NativeStore::Isolated))
            .await??;
    cmd.env("CURSOR_CONFIG_DIR", &cursor_home);
    cmd.env("CURSOR_DATA_DIR", &cursor_home);
    cmd.env("NO_COLOR", "1");
    let deadline = tokio::time::Instant::now() + request.timeout;
    let mut child = cmd.spawn()?;
    tokio::time::timeout_at(deadline, send_prompt(&mut child, &message))
        .await
        .map_err(|_| anyhow!("timed out after {}s", request.timeout.as_secs()))??;
    let out = crate::process::agent_output_by(child, deadline)
        .await
        .ok_or_else(|| anyhow!("timed out after {}s", request.timeout.as_secs()))??;
    if !out.status.success() {
        let detail = cursor_cli_error(&String::from_utf8_lossy(&out.stderr));
        return Err(match detail {
            Some(detail) => anyhow!("{}", super::one_line(&detail, 300)),
            None => super::one_shot_exit_error(out.status, &[&out.stdout]),
        });
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Err(anyhow!("returned no reply"));
    }
    Ok(text)
}

pub async fn send_prompt(child: &mut tokio::process::Child, prompt: &str) -> Result<()> {
    // Windows batch launchers reject multiline argv; Cursor accepts the prompt on stdin.
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    let result = tokio::time::timeout(TURN_WATCHDOG, stdin.write_all(prompt.as_bytes()))
        .await
        .map_err(|_| anyhow!("Cursor timed out reading its prompt"))?;
    match result {
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(Into::into),
    }
}

pub fn first_turn_prompt(text: &str) -> String {
    format!(
        "Read and follow `{PLAYBOOK_REL}` before acting. It is the OpenResearch session playbook for this worktree.\n\n{text}"
    )
}

pub fn result_usage(result: &Value, is_error: bool) -> Option<orx_system::usage::TokenUsage> {
    result
        .get("usage")
        .map(cursor_native_usage)
        .or_else(|| (!is_error).then(orx_system::usage::TokenUsage::default))
}

pub fn cursor_native_usage(usage: &Value) -> orx_system::usage::TokenUsage {
    let field = |key| usage.get(key).and_then(Value::as_u64);
    orx_system::usage::TokenUsage {
        input_tokens: field("inputTokens")
            .and_then(|input| input.checked_add(field("cacheReadTokens")?))
            .and_then(|input| input.checked_add(field("cacheWriteTokens")?)),
        output_tokens: field("outputTokens"),
        cache_read_tokens: field("cacheReadTokens"),
        cache_write_tokens: field("cacheWriteTokens"),
        reasoning_tokens: None,
    }
}

pub fn assistant_text(event: &Value) -> String {
    event
        .pointer("/message/content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

pub fn tool_call_parts(tool_call: &Value) -> (String, Option<Value>, Option<Value>) {
    if let Some(func) = tool_call.get("function") {
        let name = func
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("tool")
            .to_string();
        let args = func.get("arguments").cloned().and_then(|value| {
            if let Some(raw) = value.as_str() {
                serde_json::from_str(raw).ok()
            } else {
                Some(value)
            }
        });
        return (name, args, func.get("result").cloned());
    }
    if let Some(obj) = tool_call.as_object() {
        for (key, value) in obj {
            if let Some(stem) = key.strip_suffix("ToolCall") {
                return (
                    if stem == "shell" {
                        "Bash".into()
                    } else {
                        title_case(stem)
                    },
                    value.get("args").cloned(),
                    value.get("result").cloned(),
                );
            }
        }
    }
    ("tool".into(), None, None)
}

pub fn tool_result_text(result: &Value) -> (bool, String) {
    if let Some(success) = result.get("success") {
        if let Some(content) = success.get("content").and_then(Value::as_str) {
            return (true, content.to_string());
        }
        return (true, compact_json(success));
    }
    if let Some(error) = result.get("error") {
        let text = error
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| compact_json(error));
        return (false, text);
    }
    (true, compact_json(result))
}

pub fn compact_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub fn plan_card(parts: &[WirePart], assistant_id: &str, errored: bool) -> Option<WirePart> {
    let last_text = parts
        .iter()
        .rev()
        .find_map(|part| {
            if part.tool.as_deref() != Some("CreatePlan") {
                return None;
            }
            let state = part.state.as_ref()?;
            (state.status == "completed")
                .then(|| state.input.as_ref()?.get("plan")?.as_str())
                .flatten()
                .filter(|plan| !plan.trim().is_empty())
        })
        .or_else(|| {
            parts.iter().rev().find_map(|part| {
                (part.kind == "text")
                    .then_some(part.text.as_deref())
                    .flatten()
                    .filter(|text| !text.trim().is_empty())
            })
        })?;
    if !super::should_synthesize_plan(true, false, errored, last_text) {
        return None;
    }
    Some(WirePart::prompt(
        format!("plan-synth-{assistant_id}"),
        WirePrompt {
            kind: "plan".into(),
            plan: Some(last_text.to_string()),
            synthesized: true,
            ..Default::default()
        },
    ))
}
