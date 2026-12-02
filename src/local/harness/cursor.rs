//! Cursor harness.
//!
//! Chat: one `agent --print --output-format stream-json` child per turn. Multi-turn
//! continues via `--resume <session_id>` from the init/result `session_id`. Isolated
//! ORX worktrees are the child's `--workspace` — Cursor's own `--worktree` flag is
//! not used, so the dashboard sees the same checkout the agent edits.
//!
//! The playbook is pointed at on the first turn (the file is already in the
//! worktree via [`ensure_playbook`]); session skills land in `.cursor/skills`.
//! Print mode cannot prompt, so Ask is `--mode ask` (read-only), Auto
//! `--force`s commands, and Full access also disables the sandbox (a denial
//! has nothing to escalate to).
//!
//! Detection: `cursor-agent` / `agent` on PATH; `agent status --format json` plus
//! `CURSOR_API_KEY` for login; `agent models` for the catalog.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::detect::{
    api_key, nonempty_str, read_json, resolve_symlinks, title_case, HarnessAuthState, HarnessInfo,
    ModelInfo,
};
use super::options::{
    HarnessOptions, OptionChoice, PermissionMode, PlanActivation, REASONING_DEFAULT_ID,
};
use super::{
    Harness, OneShot, OneShotQuality, ResumeAction, TurnFailure, TurnOutcome, TurnResult,
    TURN_WATCHDOG,
};
use crate::error::{anyhow, Result};
use crate::local::chat::{
    find_part_mut, prepare_env, set_chat_session_env, DeliveryState, PromptAnswer, ResumeCtx,
    TurnCtx, WirePart, WirePrompt, WireToolState,
};
use crate::local::native_store::{self, NativeStore};
use crate::local::opencode::{ensure_playbook, PLAYBOOK_REL};
use crate::local::shell_env::installs;

const CURSOR_REINSTALL: &str = "Reinstall it from cursor.com/install";
const AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const MODELS_TIMEOUT: Duration = Duration::from_secs(15);

pub struct Cursor;

impl Cursor {
    /// `snapshot` skips `cursor_model_list` and leaves models empty until the
    /// background full pass; the account-details lookup stays deferred.
    /// It also skips the `--version` and `agent status` spawns — install is
    /// discovery alone, and auth reads `CURSOR_API_KEY` instead of asking the
    /// CLI (`authInfo` feeds `account` only; it survives `agent logout`).
    async fn detect_at(&self, snapshot: bool) -> Option<HarnessInfo> {
        let mut info = HarnessInfo::new(self.id(), self.name());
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
            // A shim that resolves to a bundled node entry is already proven
            // installed — the versions-dir name is the version, so selection
            // needs no `--version` spawn at all. Only an unresolvable shim
            // (or a plain binary) falls back to the probe sweep. The PATH/dir
            // scan itself costs seconds under load, so the pick the snapshot
            // pass remembered is tried before `cursor_candidates()` runs.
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

        // A recorded `authInfo` email is deliberately not promoted to
        // `authenticated` — `agent logout` leaves it behind; it feeds
        // `account` only.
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

#[async_trait]
impl Harness for Cursor {
    fn id(&self) -> &'static str {
        "cursor"
    }

    fn name(&self) -> &'static str {
        "Cursor"
    }

    fn supports_chat(&self) -> bool {
        true
    }

    fn supports_resume(&self) -> bool {
        true
    }

    async fn adopt(
        &self,
        _chat: &std::sync::Arc<crate::local::chat::ChatHost>,
        adoption: super::Adoption,
    ) -> Result<()> {
        if adoption.resume_at.is_none() || adoption.state["per_turn"] != true {
            return Err(anyhow!("Cursor child has no turn checkpoint"));
        }
        Ok(())
    }

    fn supports_compaction(&self) -> bool {
        true
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        self.detect_at(false).await
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        self.detect_at(true).await
    }

    async fn run_turn(&self, ctx: &mut TurnCtx) -> TurnResult {
        run_turn(ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.delivery_state()))
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        let bin = find_cursor().ok_or_else(|| anyhow!("{} is not installed", self.name()))?;
        cursor_one_shot(&bin, request).await
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none().with_permission_choices(
            vec![
                OptionChoice::described("ask", "Ask", "Answer questions without changing files"),
                OptionChoice::described("auto", "Auto", "Allow commands unless explicitly denied"),
                OptionChoice::described(
                    "full-access",
                    "Full access",
                    "Allow commands and disable the sandbox",
                ),
            ],
            "auto",
            PlanActivation::Command,
        )
    }

    async fn resume_from_prompt(
        &self,
        _ctx: &ResumeCtx,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        // End-turn plan cards only — print mode has no live protocol to reply on.
        if prompt.kind != "plan" {
            return Ok(ResumeAction::Nothing);
        }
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
            (super::synthesize_resume("plan", answer).0, true)
        };
        Ok(ResumeAction::SendMessage {
            text,
            mode: None,
            plan_mode: Some(plan_mode),
        })
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::cursor_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        vec![native_store::cursor_skills_dir()]
    }

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(".cursor/skills")
    }
}

/// Every `cursor-agent` install, then every `agent` that is actually Cursor, in
/// preference order. `agent` is a generic name, so a hit is only accepted when
/// the path (or the symlink it resolves to) names Cursor.
pub(crate) fn cursor_candidates() -> Vec<PathBuf> {
    let own = || {
        cfg!(windows)
            .then(crate::config::data_local_dir)
            .flatten()
            .map(|dir| dir.join("cursor-agent"))
    };
    let cursor_agents = installs("cursor-agent", own());
    let agents = installs("agent", own());
    // `agent` is the installer's alias binary in the same directory — where a
    // `cursor-agent` sibling exists, probing both doubles the sweep.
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

/// The executable detection selected, else the first candidate — sync callers
/// cannot probe, and must not spawn a launcher detection already skipped.
pub(crate) fn find_cursor() -> Option<PathBuf> {
    super::detect::selected_bin("cursor", cursor_candidates())
}

/// The first candidate that actually runs. The official installer leaves an
/// earlier launcher on PATH whose versions directory it removed; that stale
/// copy must not hide the install that just succeeded.
pub(super) async fn find_cursor_working() -> Option<(PathBuf, super::detect::BinProbe)> {
    super::detect::select_working("cursor", cursor_candidates(), None).await
}

fn looks_like_cursor(path: &Path) -> bool {
    let mentions_cursor = |p: &Path| p.to_string_lossy().to_ascii_lowercase().contains("cursor");
    mentions_cursor(path)
        || crate::paths::canonicalize(path).is_ok_and(|real| mentions_cursor(&real))
}

/// The real entry point a Windows `cursor-agent.cmd` delegates to. The shim
/// spawns cmd → powershell → node just to resolve a `versions/` dir — two
/// extra processes on every probe — so detection resolves that chain itself
/// and spawns `node.exe index.js` directly. `version` is the versions-dir
/// name, which is the same string `--version` prints, so a resolved shim
/// needs no version probe either.
struct BundledLaunch {
    node: PathBuf,
    index: PathBuf,
    version: Option<String>,
}

/// Resolve a cursor-agent `.cmd` shim to its bundled node entry, mirroring
/// `cursor-agent.ps1`: a `node.exe`/`index.js` next to the script wins; else
/// the newest `versions/<date>-<hash>` dir. Returns `None` for non-shim
/// binaries and stale launchers whose versions dir is gone.
fn bundled_launch(bin: &Path) -> Option<BundledLaunch> {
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
        .filter_map(|entry| entry.ok())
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

/// `YYYY.MM.DD(-HH-MM-SS)?-<hex>` → a sortable key, matching the version-dir
/// naming `cursor-agent.ps1` parses (its sort key is the padded date; the
/// optional timestamp only breaks same-day ties here).
fn version_dir_key(name: &str) -> Option<(u64, u64)> {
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
        (Some(h), Some(mi), Some(s), None) => format!("{}{}{}", h, mi, s).parse().ok()?,
        (None, None, None, None) => 0,
        _ => return None,
    };
    Some((y * 10000 + m * 100 + d, time))
}

/// The command to spawn for a candidate — the bundled node entry when the
/// shim resolves, else the candidate itself. Mirrors the shim's own env:
/// `NODE_COMPILE_CACHE` (its reason for existing — node startup is the
/// dominant probe cost) and `CURSOR_INVOKED_AS`.
fn cursor_command(bin: &Path) -> Command {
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

/// Read only the login verdict, in either shape the CLI reports.
async fn cursor_status(bin: &Path) -> Result<bool, CursorStatusError> {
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

fn apply_auth(info: &mut HarnessInfo, logged_in: Option<bool>) {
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

pub(crate) async fn account_details(bin: &Path) -> Option<Value> {
    cursor_command_json(bin, &["about", "--format", "json"])
        .await
        .ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CursorStatusError {
    Timeout,
    Process,
    UnsuccessfulExit,
    InvalidJson,
    MissingVerdict,
}

impl CursorStatusError {
    pub(crate) const ALL: [Self; 5] = [
        Self::Timeout,
        Self::Process,
        Self::UnsuccessfulExit,
        Self::InvalidJson,
        Self::MissingVerdict,
    ];

    pub(crate) fn excerpt(self) -> &'static str {
        match self {
            Self::Timeout => "Cursor status probe timed out",
            Self::Process => "Cursor status process could not run",
            Self::UnsuccessfulExit => "Cursor status exited without a usable response",
            Self::InvalidJson => "Cursor status did not return JSON",
            Self::MissingVerdict => "Cursor status response had no login verdict",
        }
    }
}

async fn cursor_command_json(bin: &Path, args: &[&str]) -> Result<Value, CursorStatusError> {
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
    // A signed-out CLI may return a valid verdict and a nonzero status.
    serde_json::from_slice(&out.stdout).map_err(|_| {
        if out.status.success() {
            CursorStatusError::InvalidJson
        } else {
            CursorStatusError::UnsuccessfulExit
        }
    })
}

/// The Full pass's probes on one binary. An API key already proves auth, so
/// `status` and the multi-second `models` catalog child run concurrently.
/// Without one, `status` is the auth oracle and `models` only runs on a
/// logged-in verdict — racing it would spend a spawn the other harnesses'
/// probes need the CPU for.
async fn cursor_spec_probes(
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

fn cursor_configured_model(config: &Value) -> Option<String> {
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

async fn cursor_model_list(bin: PathBuf) -> Option<(Vec<ModelInfo>, Option<String>)> {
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

// `agent models` lists `id - display name`, followed by a usage tip.
// It does not report effort capabilities; leave those to Cursor's model variants.
fn parse_cursor_model_list(text: &str) -> Vec<ModelInfo> {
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

fn cursor_cli_error(stderr: &str) -> Option<String> {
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

async fn cursor_one_shot(bin: &Path, request: OneShot<'_>) -> Result<String> {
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

async fn send_prompt(child: &mut tokio::process::Child, prompt: &str) -> Result<()> {
    // Windows batch launchers reject multiline argv; Cursor accepts the prompt on stdin.
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    let result = tokio::time::timeout(TURN_WATCHDOG, stdin.write_all(prompt.as_bytes()))
        .await
        .map_err(|_| anyhow!("Cursor timed out reading its prompt"))?;
    match result {
        // The normal exit path preserves Cursor's diagnostic when it rejects the request early.
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(Into::into),
    }
}

fn first_turn_prompt(text: &str) -> String {
    format!(
        "Read and follow `{PLAYBOOK_REL}` before acting. It is the OpenResearch session playbook for this worktree.\n\n{text}"
    )
}

async fn run_turn(ctx: &mut TurnCtx) -> Result<()> {
    let (mut child, mut state, mut offset) = if let Some(resume) = &ctx.resume {
        (
            crate::keep::attach(&resume.keep_id).await?,
            serde_json::from_value::<TurnState>(resume.state.clone())?,
            resume.offset,
        )
    } else {
        let bin = find_cursor().ok_or_else(|| {
            anyhow!(
                "cursor-agent not found on PATH — install Cursor CLI and run `agent login` first"
            )
        })?;
        let project = ctx.project.clone();
        let session_id = ctx.session_id.clone();
        let skills_dir = Cursor.session_skills_dir();
        let (repo, _playbook) =
            tokio::task::spawn_blocking(move || ensure_playbook(&project, &session_id, skills_dir))
                .await
                .map_err(|e| anyhow!("playbook task failed: {e}"))??;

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
            if let Some(recovery) = super::native_recovery_context(ctx, "Cursor")? {
                prompt = format!("{recovery}\n\n{prompt}");
            }
        }
        if resume.is_none() {
            prompt = first_turn_prompt(&prompt);
        }

        let mut cmd = crate::process::tokio_command(&bin);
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
        let log_path = crate::store::data_dir().join(format!("agent-{log_name}.log"));
        cmd.current_dir(&repo);
        prepare_env(&mut cmd);
        cmd.env("CURSOR_CONFIG_DIR", &cursor_home);
        if native_store == NativeStore::Isolated {
            cmd.env("CURSOR_DATA_DIR", &cursor_home);
        }
        cmd.env("NO_COLOR", "1");
        set_chat_session_env(&mut cmd, &ctx.session_id, "cursor", ctx.host.up_port())?;

        ctx.persist_delivery(DeliveryState::Unknown)?;
        let mut child = crate::keep::spawn(crate::keep::Keep {
            command: cmd.as_std(),
            io: crate::keep::Io::Pipes {
                stderr: Some(log_path.clone()),
            },
            retain: crate::keep::LOSSLESS,
            owner: crate::keep::Owner::Agent {
                harness: "cursor".into(),
                session_id: ctx.session_id.clone(),
                state: serde_json::json!({"per_turn":true}),
            }
            .to_value(),
        })
        .await
        .inspect_err(|_| {
            ctx.mark_delivery(DeliveryState::NotSent);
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
            _ = ctx.flush_due() => {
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
                ctx.mark_delivery(DeliveryState::Accepted);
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
        if let Some(card) = plan_card(&ctx.assistant.parts, &ctx.assistant.id, state.turn_errored) {
            ctx.upsert_part(card);
        }
    }
    if state.turn_errored {
        let message = ctx
            .assistant
            .parts
            .iter()
            .rev()
            .find_map(|part| part.state.as_ref()?.error.clone())
            .unwrap_or_else(|| "Cursor reported a terminal turn error".into());
        ctx.mark_terminal_failure("cursor_terminal", message);
    } else if status.code == Some(0) {
        let _ = std::fs::remove_file(log_path);
    }
    ctx.flush_at(&keeper, offset, &state)?;
    Ok(())
}

/// A success ran the init model even without output or usage; an error without usage did not.
fn result_usage(result: &Value, is_error: bool) -> Option<crate::store::TokenUsage> {
    result
        .get("usage")
        .map(cursor_native_usage)
        .or_else(|| (!is_error).then(crate::store::TokenUsage::default))
}

fn cursor_native_usage(usage: &Value) -> crate::store::TokenUsage {
    let field = |key| usage.get(key).and_then(Value::as_u64);
    crate::store::TokenUsage {
        input_tokens: field("inputTokens")
            .and_then(|input| input.checked_add(field("cacheReadTokens")?))
            .and_then(|input| input.checked_add(field("cacheWriteTokens")?)),
        output_tokens: field("outputTokens"),
        cache_read_tokens: field("cacheReadTokens"),
        cache_write_tokens: field("cacheWriteTokens"),
        reasoning_tokens: None,
    }
}

#[derive(Default, Serialize, Deserialize)]
struct TurnState {
    log_path: PathBuf,
    /// Cursor's `system/init` model label (`Auto` included), announced before the request.
    init_model: Option<String>,
    /// The request produced output, so `init_model` names an execution.
    executed: bool,
    native_session_id: Option<String>,
    text_part_id: Option<String>,
    reasoning_part_id: Option<String>,
    streamed_current: bool,
    text_seq: usize,
    text_len_before_delta: Option<usize>,
    turn_errored: bool,
    saw_result: bool,
}

fn apply_event(ctx: &mut TurnCtx, state: &mut TurnState, event: &Value) -> bool {
    if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
        state.native_session_id = Some(sid.to_string());
    }
    let kind = event.get("type").and_then(Value::as_str);
    // Output proves the init model ran even if no result (with usage) follows.
    if !state.executed && matches!(kind, Some("assistant" | "thinking" | "tool_call")) {
        state.executed = true;
        ctx.record_native_usage(
            &format!("cursor-result-{}", ctx.attempt_count_for_usage()),
            state.init_model.as_deref(),
            None,
            crate::store::TokenUsage::default(),
            None,
        );
    }
    match kind {
        Some("system") if event.get("subtype").and_then(Value::as_str) == Some("init") => {
            state.init_model = event
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_string);
            false
        }
        Some("thinking") => {
            if event.get("subtype").and_then(Value::as_str) == Some("delta") {
                if let Some(text) = event.get("text").and_then(Value::as_str) {
                    let id = match &state.reasoning_part_id {
                        Some(id) => id.clone(),
                        None => {
                            close_text_segment(state);
                            let id = next_text_id(state);
                            ctx.upsert_part(WirePart::reasoning(id.clone(), ""));
                            state.reasoning_part_id = Some(id.clone());
                            id
                        }
                    };
                    ctx.append_part_text(&id, text);
                }
            } else {
                state.reasoning_part_id = None;
            }
            false
        }
        Some("assistant") => {
            state.reasoning_part_id = None;
            apply_assistant(ctx, state, event);
            false
        }
        Some("tool_call") => {
            apply_tool_call(ctx, state, event);
            false
        }
        Some("retry") => {
            // Cursor flushes its buffered text as a delta immediately before retry.
            if let (Some(id), Some(len)) = (&state.text_part_id, state.text_len_before_delta) {
                if let Some(text) = ctx
                    .assistant
                    .parts
                    .iter()
                    .find(|part| &part.id == id)
                    .and_then(|part| part.text.as_deref())
                {
                    ctx.upsert_part(WirePart::text(id.clone(), &text[..len]));
                }
            }
            close_text_segment(state);
            false
        }
        Some("result") => {
            state.saw_result = true;
            let is_error = event
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || event.get("subtype").and_then(Value::as_str) == Some("error");
            if let Some(usage) = result_usage(event, is_error) {
                ctx.record_native_usage(
                    &format!("cursor-result-{}", ctx.attempt_count_for_usage()),
                    state.init_model.as_deref(),
                    None,
                    usage,
                    None,
                );
            }
            if is_error {
                state.turn_errored = true;
                let detail = event
                    .get("result")
                    .and_then(Value::as_str)
                    .or_else(|| event.get("error").and_then(Value::as_str))
                    .unwrap_or("Cursor reported an error")
                    .to_string();
                ctx.push_error(detail);
            } else {
                // Cursor's result concatenates progress and answers across model calls.
                ctx.mark_final_text_tail();
            }
            true
        }
        _ => false,
    }
}

fn apply_assistant(ctx: &mut TurnCtx, state: &mut TurnState, event: &Value) {
    let text = assistant_text(event);
    if text.is_empty() {
        return;
    }
    // `--stream-partial-output` emits three assistant shapes. Only the delta
    // (timestamp, no model_call_id) is new text; the others duplicate it.
    let has_ts = event.get("timestamp_ms").is_some();
    let has_mc = event.get("model_call_id").is_some();
    if has_mc || (!has_ts && state.streamed_current) {
        if !has_ts {
            close_text_segment(state);
        }
        return;
    }
    if has_ts {
        state.streamed_current = true;
        let id = match state.text_part_id.as_ref() {
            Some(id) => id.clone(),
            None => {
                let id = next_text_id(state);
                state.text_part_id = Some(id.clone());
                id
            }
        };
        if ctx.assistant.parts.iter().all(|part| part.id != id) {
            ctx.upsert_part(WirePart::text(id.clone(), ""));
        }
        state.text_len_before_delta = ctx
            .assistant
            .parts
            .iter()
            .find(|part| part.id == id)
            .and_then(|part| part.text.as_ref())
            .map(String::len);
        ctx.append_part_text(&id, &text);
    } else {
        let id = state
            .text_part_id
            .take()
            .unwrap_or_else(|| next_text_id(state));
        ctx.upsert_part(WirePart::text(id, &text));
        close_text_segment(state);
    }
}

fn apply_tool_call(ctx: &mut TurnCtx, state: &mut TurnState, event: &Value) {
    state.reasoning_part_id = None;
    close_text_segment(state);
    let subtype = event.get("subtype").and_then(Value::as_str).unwrap_or("");
    let call_id = event
        .get("call_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("tool-{}", state.text_seq));
    let (name, args, result) = tool_call_parts(event.get("tool_call").unwrap_or(&Value::Null));
    match subtype {
        "started" => {
            ctx.upsert_part(WirePart {
                id: call_id,
                kind: "tool".into(),
                text: None,
                tool: Some(name),
                state: Some(WireToolState {
                    status: "running".into(),
                    input: args,
                    output: None,
                    error: None,
                    title: None,
                }),
                prompt: None,
                phase: None,
                children: Vec::new(),
                orx: None,
            });
        }
        "completed" => {
            let (ok, output) = result
                .as_ref()
                .map(tool_result_text)
                .unwrap_or((true, String::new()));
            if let Some(part) = find_part_mut(&mut ctx.assistant.parts, &call_id) {
                if let Some(part_state) = part.state.as_mut() {
                    part_state.status = if ok { "completed" } else { "error" }.into();
                    if ok {
                        part_state.output = Some(output);
                    } else {
                        part_state.error = Some(output);
                    }
                }
            } else {
                ctx.upsert_part(WirePart {
                    id: call_id,
                    kind: "tool".into(),
                    text: None,
                    tool: Some(name),
                    state: Some(WireToolState {
                        status: if ok { "completed" } else { "error" }.into(),
                        input: args,
                        output: ok.then_some(output.clone()),
                        error: (!ok).then_some(output),
                        title: None,
                    }),
                    prompt: None,
                    phase: None,
                    children: Vec::new(),
                    orx: None,
                });
            }
        }
        _ => {}
    }
}

fn assistant_text(event: &Value) -> String {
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

fn tool_call_parts(tool_call: &Value) -> (String, Option<Value>, Option<Value>) {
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

fn tool_result_text(result: &Value) -> (bool, String) {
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

fn compact_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn next_text_id(state: &mut TurnState) -> String {
    state.text_seq += 1;
    format!("text-{}", state.text_seq)
}

fn close_text_segment(state: &mut TurnState) {
    state.text_part_id = None;
    state.streamed_current = false;
    state.text_len_before_delta = None;
}

fn plan_card(parts: &[WirePart], assistant_id: &str, errored: bool) -> Option<WirePart> {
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
