pub mod adoption;
mod agent_sink;
pub mod delegation;
pub mod handoff;
pub mod instructions;
pub mod news;
pub mod swarm;

pub use crate::harness::api::{
    find_part_mut, upsert_preserving_children, ContextUsage, MessagePhase, PromptAnswer, Resume,
    SteerMessage, TextAnnotation, WireMessage, WirePart, WirePrompt, WireToolState,
    ORX_MESSAGE_PREFIX,
};
pub use crate::harness::api::{
    with_selected_chat_context, DeliveryState, OrxDisplay, OrxKind, OrxSource,
};
pub use crate::shell_env::prepare_env;
use crate::store::TurnStoreExt;
pub use adoption::{adopt_kept_work, stop_kept};
pub use agent_sink::{session_events, settle_interrupted};
pub use orx_system::invocation::{in_local_session, LOCAL_SESSION_ENV};

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, Mutex};

use crate::error::{anyhow, Result};
use crate::event::UiEvent;
use crate::model::LocalProject;
use crate::opencode::AgentHost;
#[cfg(not(windows))]
use crate::shell_env::orx_bin_dir;
use crate::store::{
    now_ms, Store, StoredChatMessage, StoredChatSession, StoredChatTurn, UsageReports,
};

const FLUSH_INTERVAL: Duration = Duration::from_millis(75);

const TOOL_TEXT_CAP: usize = 16_000;

const TOOL_TEXT_TRUNCATION_MARKER: &str = "\n… [output truncated]";

const TOOL_TARGET_CAP: usize = 256;

const TOOL_TARGET_INSPECTION_CAP: usize = 1_024;

const TOOL_TARGET_SCAN_BYTES: usize = 256_000;

const CHAT_TARGET_FILE_ENV: &str = "ORX_CHAT_TARGET_FILE";

const CHAT_TARGET_POINTER_ENV: &str = "ORX_CHAT_TARGET_POINTER";

pub fn cap_tool_text(text: &mut String) {
    if text.len() <= TOOL_TEXT_CAP {
        return;
    }
    let char_count = text.chars().count();
    if char_count <= TOOL_TEXT_CAP {
        return;
    }
    let retained = TOOL_TEXT_CAP - TOOL_TEXT_TRUNCATION_MARKER.chars().count();
    let head_chars = retained / 2;
    let tail_chars = retained - head_chars;
    let head_end = text
        .char_indices()
        .nth(head_chars)
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    let tail_start = text
        .char_indices()
        .nth(char_count - tail_chars)
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    let mut capped = String::with_capacity(text.len().min(TOOL_TEXT_CAP));
    capped.push_str(&text[..head_end]);
    capped.push_str(TOOL_TEXT_TRUNCATION_MARKER);
    capped.push_str(&text[tail_start..]);
    *text = capped;
}

fn bounded_tool_scan_windows(text: &str) -> Vec<&str> {
    if text.len() <= TOOL_TARGET_SCAN_BYTES {
        return vec![text];
    }
    let window_bytes = TOOL_TARGET_SCAN_BYTES / 2;
    let mut end = window_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut start = text.len() - window_bytes;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    vec![&text[..end], &text[start..]]
}

fn valid_tool_target(value: &str) -> bool {
    let bytes = value.as_bytes();
    (bytes.len() == 8 && bytes.iter().all(u8::is_ascii_hexdigit))
        || (bytes.len() == 36
            && bytes.iter().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    *byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            }))
}

fn tool_command(input: &serde_json::Map<String, Value>) -> &str {
    let arguments = input.get("arguments").and_then(Value::as_object);
    [
        input.get("command"),
        input.get("cmd"),
        arguments.and_then(|a| a.get("command")),
        arguments.and_then(|a| a.get("cmd")),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_str)
    .unwrap_or("")
}

fn push_tool_target(targets: &mut Vec<String>, seen: &mut HashSet<String>, value: &str) {
    if targets.len() >= TOOL_TARGET_CAP {
        return;
    }
    let candidate = value.trim_matches(|char: char| !char.is_ascii_hexdigit() && char != '-');
    if valid_tool_target(candidate) {
        let normalized = candidate.to_ascii_lowercase();
        if seen.insert(normalized.clone()) {
            targets.push(normalized);
        }
    }
}

fn marker_tool_targets(
    text: &str,
    resource: &str,
    targets: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    let marker = if resource == "runs" {
        "[orx-run:"
    } else {
        "[orx-experiment:"
    };
    for line in text.lines() {
        if targets.len() >= TOOL_TARGET_CAP {
            break;
        }
        let trimmed = line.trim();
        if let Some(start) = trimmed.find(marker) {
            if let Some(value) = trimmed[start + marker.len()..].split(']').next() {
                push_tool_target(targets, seen, value);
            }
        }
    }
}

fn heuristic_tool_targets(
    text: &str,
    resource: &str,
    targets: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    let endpoint = format!("/{resource}/");
    for line in text.lines() {
        if targets.len() >= TOOL_TARGET_CAP {
            break;
        }
        let trimmed = line.trim();
        if let Some(start) = trimmed.find(&endpoint) {
            if let Some(value) = trimmed[start + endpoint.len()..]
                .split(|char: char| !char.is_ascii_hexdigit() && char != '-')
                .next()
            {
                push_tool_target(targets, seen, value);
            }
        }
        if resource == "runs" {
            let lower = trimmed.to_ascii_lowercase();
            if let Some(value) = lower.strip_prefix("run id:") {
                push_tool_target(targets, seen, value);
            }
        } else if let Some(value) = trimmed.strip_prefix("id:") {
            push_tool_target(targets, seen, value);
        }
    }
}

fn strip_tool_target_markers(text: &mut String) {
    if !text.contains("[orx-") {
        return;
    }
    let filtered = text
        .split_inclusive('\n')
        .filter(|line| {
            let trimmed = line.trim();
            !(trimmed.starts_with("[orx-run:") || trimmed.starts_with("[orx-experiment:"))
                || !trimmed.ends_with(']')
        })
        .collect::<String>();
    *text = filtered;
}

fn preserve_tool_targets(state: &mut WireToolState) {
    let Some(input) = state.input.as_mut().and_then(Value::as_object_mut) else {
        return;
    };
    let normalized_command = tool_command(input)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let resource = if normalized_command.contains("orx logs") {
        "runs"
    } else if normalized_command.contains("orx exp status")
        || normalized_command.contains("orx exp desc")
    {
        "experiments"
    } else {
        return;
    };
    let key = if resource == "runs" {
        "runTargetIds"
    } else {
        "experimentTargetIds"
    };
    let authority_key = format!("{key}Authoritative");
    let texts = [state.output.as_deref(), state.error.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let mut marker_targets = Vec::new();
    let mut marker_seen = HashSet::new();
    for text in &texts {
        for window in bounded_tool_scan_windows(text) {
            marker_tool_targets(window, resource, &mut marker_targets, &mut marker_seen);
        }
    }
    let previously_authoritative = input
        .get(&authority_key)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let authoritative = !marker_targets.is_empty() || previously_authoritative;
    let existing = input
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(TOOL_TARGET_INSPECTION_CAP)
        .collect::<Vec<_>>();
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    if !marker_targets.is_empty() {
        if previously_authoritative {
            for target in existing {
                push_tool_target(&mut targets, &mut seen, target);
            }
        }
        for target in marker_targets {
            push_tool_target(&mut targets, &mut seen, &target);
        }
    } else {
        for target in existing {
            push_tool_target(&mut targets, &mut seen, target);
        }
        if !authoritative {
            for text in &texts {
                for window in bounded_tool_scan_windows(text) {
                    heuristic_tool_targets(window, resource, &mut targets, &mut seen);
                }
            }
        }
    }
    if !targets.is_empty() {
        input.insert(key.into(), json!(targets));
    }
    if authoritative {
        input.insert(authority_key, Value::Bool(true));
    }
    if let Some(legacy) = input.get("targetIds").and_then(Value::as_array) {
        let mut normalized = Vec::new();
        let mut legacy_seen = HashSet::new();
        for target in legacy
            .iter()
            .take(TOOL_TARGET_INSPECTION_CAP)
            .filter_map(Value::as_str)
        {
            push_tool_target(&mut normalized, &mut legacy_seen, target);
        }
        input.insert("targetIds".into(), json!(normalized));
    }
    if let Some(output) = state.output.as_mut() {
        cap_tool_text(output);
    }
    if let Some(error) = state.error.as_mut() {
        cap_tool_text(error);
    }
    if let Some(output) = state.output.as_mut() {
        strip_tool_target_markers(output);
    }
    if let Some(error) = state.error.as_mut() {
        strip_tool_target_markers(error);
    }
}

fn safe_session_name(session_id: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(session_id.len() * 2);
    for byte in session_id.as_bytes() {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

fn target_event_path(session_id: &str, message_id: &str) -> PathBuf {
    let safe = safe_session_name(session_id);
    let message = safe_session_name(message_id);
    crate::store::data_dir()
        .join("chat-targets")
        .join(format!("{safe}-{message}.events"))
}

fn target_event_pointer(session_id: &str) -> PathBuf {
    crate::store::data_dir()
        .join("chat-targets")
        .join(format!("{}.current", safe_session_name(session_id)))
}

const CHAT_SHELL_ENV: &str = "env";

pub fn export_to_chat_shell(session_id: &str, vars: &[(&str, &str)]) -> Result<bool> {
    use std::io::Write;

    let dir = shell_hook_dir(session_id);
    if !dir.join("bash_env").is_file() {
        return Ok(false);
    }
    let lines: String = vars
        .iter()
        .map(|(key, value)| format!("export {key}='{}'\n", value.replace('\'', "'\\''")))
        .collect();
    let path = dir.join(CHAT_SHELL_ENV);
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(lines.as_bytes()))
        .map_err(|error| anyhow!("could not write {}: {error}", path.display()))?;
    Ok(true)
}

fn shell_hook_dir(session_id: &str) -> PathBuf {
    crate::store::data_dir()
        .join("chat-shell")
        .join(safe_session_name(session_id))
}

fn target_event_start(session_id: &str, message_id: &str) -> (PathBuf, u64) {
    let path = target_event_path(session_id, message_id);
    let _ = std::fs::remove_file(&path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::File::create(&path);
    let _ = std::fs::write(
        target_event_pointer(session_id),
        path.to_string_lossy().as_bytes(),
    );
    (path, 0)
}

pub fn record_chat_target(resource: &str, target: &str) {
    let Some(path) = std::env::var_os(CHAT_TARGET_FILE_ENV).map(PathBuf::from) else {
        return;
    };
    if !matches!(resource, "runs" | "experiments") || !valid_tool_target(target) {
        return;
    }
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    if let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(path)
    {
        let scope = std::env::var("ORX_CHAT_TOOL_SCOPE").unwrap_or_default();
        let command = std::env::var("ORX_CHAT_TOOL_COMMAND").unwrap_or_default();
        let cwd = std::env::current_dir()
            .ok()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let event = json!({
            "scope": scope,
            "command": command,
            "cwd": cwd,
            "resource": resource,
            "target": target,
        });
        if let Ok(mut encoded) = serde_json::to_vec(&event) {
            encoded.push(b'\n');
            let mut lock = fd_lock::RwLock::new(file);
            if let Ok(mut guard) = lock.write() {
                let _ = guard.write_all(&encoded);
            };
        }
    }
}

fn target_command_matches(command: &str, command_hint: &str, resource: &str) -> bool {
    let resource_matches = if resource == "runs" {
        command.contains("orx logs")
    } else {
        command.contains("orx exp status") || command.contains("orx exp desc")
    };
    resource_matches
        && (command_hint.is_empty()
            || command.contains(command_hint)
            || command_hint.contains(command))
}

fn target_candidates(
    parts: &[WirePart],
    command_hint: &str,
    resource: &str,
    candidates: &mut Vec<(String, String, Option<String>)>,
) {
    for part in parts.iter().rev() {
        target_candidates(&part.children, command_hint, resource, candidates);
        let Some(input) = part
            .state
            .as_ref()
            .and_then(|state| state.input.as_ref())
            .and_then(Value::as_object)
        else {
            continue;
        };
        let command = tool_command(input)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        if target_command_matches(&command, command_hint, resource) {
            let cwd = input
                .get("cwd")
                .or_else(|| input.get("workdir"))
                .and_then(Value::as_str)
                .map(str::to_string);
            candidates.push((part.id.clone(), command, cwd));
        }
    }
}

fn attach_target_to_ids(
    parts: &mut [WirePart],
    part_ids: &HashSet<String>,
    resource: &str,
    target: &str,
) {
    for part in parts {
        attach_target_to_ids(&mut part.children, part_ids, resource, target);
        if !part_ids.contains(&part.id) {
            continue;
        }
        let Some(input) = part
            .state
            .as_mut()
            .and_then(|state| state.input.as_mut())
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        let key = if resource == "runs" {
            "runTargetIds"
        } else {
            "experimentTargetIds"
        };
        let mut targets = input
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(TOOL_TARGET_INSPECTION_CAP)
            .map(str::to_string)
            .collect::<Vec<_>>();
        let mut seen = targets
            .iter()
            .map(|value| value.to_ascii_lowercase())
            .collect();
        push_tool_target(&mut targets, &mut seen, target);
        input.insert(key.into(), json!(targets));
        input.insert(format!("{key}Authoritative"), Value::Bool(true));
    }
}

fn attach_target_event(
    parts: &mut [WirePart],
    bound_part_ids: Option<&[String]>,
    claimed_part_ids: &HashSet<String>,
    command_hint: &str,
    cwd_hint: &str,
    resource: &str,
    target: &str,
) -> Vec<String> {
    let ids = if let Some(bound) = bound_part_ids {
        bound.iter().cloned().collect::<HashSet<_>>()
    } else {
        let normalized_hint = command_hint
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let mut candidates = Vec::new();
        target_candidates(parts, &normalized_hint, resource, &mut candidates);
        if !cwd_hint.is_empty()
            && candidates
                .iter()
                .any(|(_, _, cwd)| cwd.as_deref() == Some(cwd_hint))
        {
            candidates.retain(|(_, _, cwd)| cwd.as_deref() == Some(cwd_hint));
        }
        candidates.retain(|(id, _, _)| !claimed_part_ids.contains(id));
        let Some((_, selected_command, _)) = candidates.first() else {
            return Vec::new();
        };
        let selected_command = selected_command.clone();
        let ids = candidates
            .into_iter()
            .filter(|(_, command, _)| command == &selected_command)
            .map(|(id, _, _)| id)
            .collect::<HashSet<_>>();
        if ids.len() != 1 {
            return Vec::new();
        }
        ids
    };
    attach_target_to_ids(parts, &ids, resource, target);
    ids.into_iter().collect()
}

fn reconcile_target_file(session_id: &str, message_id: &str) -> Option<WireMessage> {
    let path = target_event_path(session_id, message_id);
    let mut contents = String::new();
    if let Ok(file) = std::fs::File::open(&path) {
        let _ = file
            .take(TOOL_TARGET_SCAN_BYTES as u64)
            .read_to_string(&mut contents);
    }
    let Ok(store) = Store::open() else {
        return None;
    };
    let Ok(messages) = store.list_chat_messages(session_id) else {
        return None;
    };
    let stored = messages.iter().find(|message| message.id == message_id)?;
    let mut message = stored_to_wire(stored);
    let mut bindings = HashMap::new();
    let mut claimed = HashSet::new();
    for line in contents.lines().take(TOOL_TARGET_INSPECTION_CAP) {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let (Some(scope), Some(command), Some(resource), Some(target)) = (
            event.get("scope").and_then(Value::as_str),
            event.get("command").and_then(Value::as_str),
            event.get("resource").and_then(Value::as_str),
            event.get("target").and_then(Value::as_str),
        ) else {
            continue;
        };
        let cwd = event.get("cwd").and_then(Value::as_str).unwrap_or_default();
        let bound = bindings.get(scope).map(Vec::as_slice);
        let part_ids = attach_target_event(
            &mut message.parts,
            bound,
            &claimed,
            command,
            cwd,
            resource,
            target,
        );
        if part_ids.is_empty() {
            continue;
        }
        bindings
            .entry(scope.to_string())
            .or_insert_with(|| part_ids.clone());
        claimed.extend(part_ids);
    }
    settle_interrupted_tool_parts(&mut message.parts);
    if store
        .upsert_chat_message(&StoredChatMessage {
            id: message.id.clone(),
            session_id: session_id.to_string(),
            role: message.role.clone(),
            parts_json: serde_json::to_value(&message.parts).ok()?,
            ..stored.clone()
        })
        .is_err()
    {
        return None;
    }
    let _ = std::fs::remove_file(path);
    remove_target_pointer_if_matches(session_id, message_id);
    Some(message)
}

fn settle_interrupted_tool_parts(parts: &mut [WirePart]) {
    for part in parts {
        settle_interrupted_tool_parts(&mut part.children);
        if let Some(state) = part.state.as_mut() {
            if state.status == "running" {
                state.status = "interrupted".into();
            }
        }
    }
}

fn remove_target_pointer_if_matches(session_id: &str, message_id: &str) {
    let pointer = target_event_pointer(session_id);
    let expected = target_event_path(session_id, message_id);
    if std::fs::read_to_string(&pointer)
        .ok()
        .is_some_and(|path| path == expected.to_string_lossy())
    {
        let _ = std::fs::remove_file(pointer);
    }
}

pub fn cleanup_session_transcript_artifacts(session_id: &str) {
    let directory = crate::store::data_dir().join("chat-targets");
    let prefix = format!("{}-", safe_session_name(session_id));
    if let Ok(entries) = std::fs::read_dir(&directory) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with(&prefix) && name.ends_with(".events") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let _ = std::fs::remove_file(target_event_pointer(session_id));
    let _ = std::fs::remove_dir_all(shell_hook_dir(session_id));
}

fn cap_tool_parts(parts: &mut [WirePart]) {
    for part in parts.iter_mut() {
        if let Some(state) = part.state.as_mut() {
            preserve_tool_targets(state);
            if let Some(output) = state.output.as_mut() {
                cap_tool_text(output);
            }
            if let Some(error) = state.error.as_mut() {
                cap_tool_text(error);
            }
        }
        cap_tool_parts(&mut part.children);
    }
}

fn tool_state_signature(parts: &[WirePart]) -> Vec<(String, String)> {
    fn collect(parts: &[WirePart], parent: &str, states: &mut Vec<(String, String)>) {
        for part in parts {
            let path = if parent.is_empty() {
                part.id.clone()
            } else {
                format!("{parent}/{}", part.id)
            };
            if let Some(state) = &part.state {
                states.push((path.clone(), state.status.clone()));
            }
            collect(&part.children, &path, states);
        }
    }

    let mut states = Vec::new();
    collect(parts, "", &mut states);
    states
}

const BRIDGE_ANSWER_TIMEOUT: Duration = Duration::from_secs(55 * 60);

pub use crate::store::attachments::ATTACHMENTS_DIR;

pub fn attachments_dir() -> Result<std::path::PathBuf> {
    let dir = crate::store::data_dir().join(ATTACHMENTS_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|e| anyhow!("Could not create {}: {}", dir.display(), e))?;
    Ok(dir)
}

pub use crate::store::attachments::{attachment_path, stays_in_attachments_dir};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatSession {
    pub id: String,
    pub project_id: String,
    pub pending_project: Option<PendingProject>,
    #[schemars(with = "orx_system::ids::HarnessId")]
    pub harness: String,
    pub profile: Option<String>,
    pub harness_name: Option<String>,
    #[serde(skip_deserializing)]
    pub harness_options: Option<crate::harness::HarnessOptions>,
    pub native_configuration: Option<Value>,
    #[schemars(with = "Option<Vec<crate::model_routes::HarnessModel>>")]
    pub native_models: Option<Value>,
    pub title: Option<String>,
    pub title_source: Option<String>,
    pub suggested_project_name: Option<String>,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub plan_mode: bool,
    pub reasoning_level: Option<String>,
    pub archived: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub busy: bool,
    #[schemars(with = "Option<ContextUsage>")]
    pub context_usage: Option<Value>,
    pub active_leaf_id: Option<String>,
    pub side_parent_session_id: Option<String>,
    pub delegate: Option<delegation::Delegate>,
    pub swarm_id: Option<String>,
    pub goal: Option<String>,
    pub limit_timer_stopped: Option<bool>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Background {
    pub count: usize,
    pub since: i64,
    pub tasks: Vec<BackgroundTask>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct BackgroundTask {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingProject {
    pub name: String,
    pub path: String,
    pub proposal: Option<String>,
    pub requested_at: i64,
}

pub fn session_json(s: &StoredChatSession, busy: bool) -> ChatSession {
    session_json_with(Store::open().ok().as_ref(), s, busy)
}

pub fn session_json_with(store: Option<&Store>, s: &StoredChatSession, busy: bool) -> ChatSession {
    let delegate = store.and_then(|store| {
        delegation::session_links(store, s).unwrap_or_else(|error| {
            eprintln!("orx up: delegate of {}: {error}", s.id);
            None
        })
    });
    let acp = crate::harness::caps(&s.harness)
        .acp
        .then(|| store?.acp_session_state(&s.id).ok().flatten())
        .flatten();
    let pending_handoff = acp.is_some()
        && store
            .and_then(|store| handoff::position_for(store, s).ok())
            .is_some_and(|position| position.switched);
    let native_configuration = acp
        .as_ref()
        .filter(|_| !pending_handoff)
        .map(|state| &state.configuration);
    let native_model = native_configuration.and_then(crate::harness::acp::current_model);
    let native_models = native_configuration
        .map(|configuration| {
            let mut models = json!(crate::harness::acp::advertised_models(configuration));
            crate::model_routes::name_models(&s.harness, &mut models);
            models
        })
        .filter(|models| models.as_array().is_some_and(|models| !models.is_empty()));
    let pending_project = store
        .and_then(|store| store.chat_project_move(&s.id).ok().flatten())
        .map(|waiting| PendingProject {
            name: waiting.name,
            path: waiting.path,
            proposal: waiting.proposal,
            requested_at: waiting.requested_at,
        });
    let swarm_id = store.and_then(|store| {
        store.swarm_id_of_session(&s.id).unwrap_or_else(|error| {
            eprintln!("orx up: swarm of {}: {error}", s.id);
            None
        })
    });
    let limit_timer_stopped = store.and_then(|store| {
        store
            .chat_limit_timer_stopped(&s.id)
            .map_err(|error| eprintln!("orx up: limit timer of {}: {error}", s.id))
            .ok()
    });
    ChatSession {
        id: s.id.clone(),
        project_id: s.project_id.clone(),
        pending_project,
        harness: s.harness.clone(),
        profile: s.profile_id.clone(),
        harness_name: acp.as_ref().map(|state| state.launch.name.clone()),
        harness_options: acp
            .as_ref()
            .map(|_| crate::harness::acp::approval_options()),
        native_configuration: native_configuration.cloned(),
        native_models,
        title: s.title.clone(),
        title_source: s.title_source.clone(),
        suggested_project_name: store
            .and_then(|store| store.suggested_project_name(&s.id).ok().flatten()),
        model: native_model
            .or(s
                .model
                .as_deref()
                .filter(|m| crate::harness::concrete_model(m)))
            .map(str::to_owned),
        service_tier: s.service_tier.clone(),
        permission_mode: crate::harness::effective_permission_id(
            &s.harness,
            s.permission_mode.as_deref(),
        ),
        plan_mode: s.plan_mode,
        reasoning_level: s.reasoning_level.clone(),
        archived: s.archived,
        created_at: s.created_at,
        updated_at: s.updated_at,
        busy,
        context_usage: s.context_usage_json.clone(),
        active_leaf_id: s.active_leaf_id.clone(),
        side_parent_session_id: s.side_parent_session_id.clone(),
        delegate,
        swarm_id,
        goal: s.goal.clone(),
        limit_timer_stopped,
    }
}

pub fn project_model(value: &mut ChatSession, session: &StoredChatSession, catalog: &Value) {
    if value
        .model
        .as_deref()
        .is_some_and(crate::harness::concrete_model)
    {
        return;
    }
    value.model =
        crate::harness::catalog_default(catalog, &session.harness, session.profile_id.as_deref());
}

pub fn message_json(m: &WireMessage, session_id: &str) -> crate::event::MessageEvent {
    crate::event::MessageEvent {
        session_id: session_id.to_owned(),
        message: m.clone(),
    }
}

pub fn stored_parts(m: &StoredChatMessage) -> Vec<WirePart> {
    Deserialize::deserialize(&m.parts_json).unwrap_or_else(|error| {
        eprintln!(
            "orx up: message {} of chat {} has unreadable parts, read as none: {error}",
            m.id, m.session_id
        );
        Vec::new()
    })
}

pub fn stored_to_wire(m: &StoredChatMessage) -> WireMessage {
    let mut message = WireMessage {
        id: m.id.clone(),
        role: m.role.clone(),
        parts: stored_parts(m),
        created_at: m.created_at,
        completed_at: m.completed_at,
        parent_id: m.parent_id.clone(),
    };
    for part in &mut message.parts {
        if part.id == "turn-recovery" {
            classify_turn_failure(part);
        }
    }
    cap_tool_parts(&mut message.parts);
    message
}

fn classify_turn_failure(part: &mut WirePart) {
    let Some(state) = part.state.as_mut() else {
        return;
    };
    let Some((input, message)) = state
        .input
        .as_mut()
        .and_then(Value::as_object_mut)
        .zip(state.error.as_deref())
    else {
        return;
    };
    if input.contains_key("cause") {
        return;
    }
    let kind = input.get("errorKind").and_then(Value::as_str);
    if let Some(cause) = crate::harness::failure_cause(kind.unwrap_or_default(), message) {
        input.insert("cause".into(), json!(cause));
    }
}

pub const USER_SHELL_TOOL: &str = "bash";

const COMPACTED_TOOL: &str = "compacted";

fn fail_running_compaction(parts: &mut [WirePart]) {
    for part in parts {
        if part.tool.as_deref() != Some(COMPACTED_TOOL) {
            continue;
        }
        if let Some(state) = part.state.as_mut() {
            if state.status == "running" {
                state.status = "error".into();
            }
        }
    }
}

pub const COMPACT_SUMMARY_TIMEOUT: Duration = Duration::from_secs(180);

pub const COMPACT_SYSTEM_PROMPT: &str = "You are compacting a coding chat so it can continue in a fresh session. \
Summarize the transcript below: what the user is trying to do, the decisions taken and why, the files and commands that matter, \
what is done, and what is still open. Keep specifics — paths, ids, names, numbers. Write the summary only.";

pub use crate::process::kill_shell_group;

impl TurnHost {
    pub async fn compact_session(self: &Arc<Self>, session_id: &str) -> Result<WireMessage> {
        let Some(guard) = TurnGuard::claim(self, session_id, None).await else {
            return Err(anyhow!("session is busy — interrupt it first"));
        };
        let session = {
            let store = Store::open()?;
            store
                .get_chat_session(session_id)?
                .ok_or_else(|| anyhow!("chat session is gone"))?
        };
        let harness = crate::harness::session_harness(&session.harness, session_id)
            .ok_or_else(|| anyhow!("unknown agent `{}`", session.harness))?;
        if !harness.supports_compaction() {
            return Err(anyhow!("Compaction is not supported by {}", harness.name()));
        }
        if crate::harness::caps(&session.harness).compaction_needs_model
            && session
                .model
                .as_deref()
                .is_none_or(|model| model.trim().is_empty())
            && (session.native_session_id.is_none()
                || self.opencode.resident_model(session_id).await.is_none())
        {
            return Err(anyhow!(
                "Select an OpenCode model before compacting this chat"
            ));
        }
        let snapshot = crate::harness::compaction_snapshot(session_id)?;
        if snapshot.trim().is_empty() {
            return Err(anyhow!("this chat has nothing to compact yet"));
        }
        let (marker, delegator) = {
            let store = Store::open()?;
            let marker =
                self.publish_compaction_marker(&store, session_id, None, "running", None, false)?;
            (marker, Self::delegator(&store, session_id))
        };

        let host = self.clone();
        let owned_session = session_id.to_string();
        let owned_marker = marker.clone();
        let mut turns = self.turns.lock().await;
        let handle = tokio::spawn(async move {
            host.run_compaction(owned_session, session, snapshot, owned_marker)
                .await;
        });
        turns.insert(
            session_id.to_string(),
            TurnState::Active(ActiveTurn {
                handle,
                message_id: marker.id.clone(),
                turn_id: format!("compact_{}", marker.id),
            }),
        );
        self.emit_busy(session_id, true, delegator);
        drop(turns);
        guard.defuse();
        Ok(marker)
    }

    async fn run_compaction(
        self: Arc<Self>,
        session_id: String,
        session: StoredChatSession,
        snapshot: String,
        marker: WireMessage,
    ) {
        let outcome = self
            .compaction_outcome(&session_id, &session, &snapshot)
            .await;
        if self.owns_compaction(&session_id, &marker.id).await {
            if let Ok(store) = Store::open() {
                let (reseeded, settled) = match outcome {
                    Ok(reseed) => {
                        let was_reseeded = reseed.is_some();
                        let err = self
                            .apply_compaction(&store, &session_id, reseed)
                            .and_then(|()| store.set_chat_session_archived(&session_id, false))
                            .err();
                        (was_reseeded && err.is_none(), err)
                    }
                    Err(error) => (false, Some(error)),
                };
                let (status, detail) = match &settled {
                    Some(error) => ("error", Some(error.to_string())),
                    None => ("completed", None),
                };
                if self.owns_compaction(&session_id, &marker.id).await {
                    let _ = self.publish_compaction_marker(
                        &store,
                        &session_id,
                        Some(&marker),
                        status,
                        detail,
                        reseeded,
                    );
                }
            }
        }
        self.finish_turn(&session_id, Some(&marker.id), true).await;
        self.drain_queue(&session_id).await;
    }

    pub async fn compaction_outcome(
        self: &Arc<Self>,
        session_id: &str,
        session: &StoredChatSession,
        snapshot: &str,
    ) -> Result<Option<String>> {
        let harness = crate::harness::session_harness(&session.harness, session_id)
            .ok_or_else(|| anyhow!("unknown agent `{}`", session.harness))?;
        if let Some(profile) = &session.profile_id {
            crate::agent_profiles::home(profile, &session.harness)?;
        }
        let ctx = crate::harness::CompactCtx {
            profile: session.profile_id.clone(),
            host: self.clone(),
            session_id: session_id.to_string(),
            native_session_id: session
                .native_session_id
                .clone()
                .filter(|_| session.native_fork_at.is_none()),
            model: session.model.clone(),
            project: Store::open()?
                .get_local_project(&session.project_id)?
                .ok_or_else(|| anyhow!("project is gone"))?,
            permission_mode: session
                .permission_mode
                .as_deref()
                .and_then(|mode| crate::harness::permission_mode_for(&session.harness, mode)),
            plan_mode: session.plan_mode,
            service_tier: session.service_tier.clone(),
            reasoning_level: session.reasoning_level.clone(),
        };
        match harness.compact(&ctx).await? {
            crate::harness::CompactOutcome::Native => Ok(None),
            crate::harness::CompactOutcome::Fallback => Ok(Some(
                self.compaction_summary(session, harness.as_ref(), snapshot)
                    .await?,
            )),
        }
    }

    pub fn apply_compaction(
        &self,
        store: &Store,
        session_id: &str,
        reseed: Option<String>,
    ) -> Result<()> {
        if let Some(summary) = reseed {
            store.set_chat_session_bootstrap_context(session_id, Some(&summary))?;
            store.set_chat_session_native_id(session_id, None)?;
        }
        store.clear_chat_session_context_usage(session_id)?;
        self.emit(UiEvent::ChatUsage {
            session_id: session_id.into(),
            usage: None,
        });
        Ok(())
    }

    pub fn plan_resume_compaction(
        &self,
        store: &Store,
        session_id: &str,
        flag_wake: bool,
    ) -> Option<ResumeCompaction> {
        let session = store.get_chat_session(session_id).ok()??;
        if session.archived {
            return None;
        }
        let usage = session
            .context_usage_json
            .as_ref()
            .and_then(|json| ContextUsage::deserialize(json).ok())?;
        let crowded = flag_wake
            && usage
                .context_window
                .filter(|window| *window > 0)
                .is_some_and(|window| {
                    usage.used_tokens as f64 >= WAKE_COMPACT_SHARE * window as f64
                });
        let cold = usage.used_tokens >= COLD_COMPACT_MIN_TOKENS
            && usage
                .cache_warmed_at
                .zip(usage.cache_ttl_secs)
                .is_some_and(|(at, ttl)| at + ttl as i64 * 1000 <= now_ms());
        if !crowded && !cold {
            return None;
        }
        let supported = crate::harness::session_harness(&session.harness, session_id)
            .is_some_and(|harness| harness.supports_compaction());
        let snapshot = crate::harness::compaction_snapshot(session_id).unwrap_or_default();
        if !supported || snapshot.trim().is_empty() {
            return None;
        }
        Some(ResumeCompaction {
            session_id: session_id.to_string(),
            session,
            snapshot,
        })
    }

    pub async fn spawn_resume_compaction<F, Fut>(
        self: &Arc<Self>,
        plan: ResumeCompaction,
        guard: TurnGuard,
        resume: F,
    ) -> std::result::Result<(), TurnGuard>
    where
        F: FnOnce(Arc<Self>, TurnGuard) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (marker, delegator) = {
            let Ok(store) = Store::open() else {
                return Err(guard);
            };
            let Ok(marker) = self.publish_compaction_marker(
                &store,
                &plan.session_id,
                None,
                "running",
                None,
                false,
            ) else {
                return Err(guard);
            };
            (marker, Self::delegator(&store, &plan.session_id))
        };
        let mut turns = self.turns.lock().await;
        if !matches!(
            turns.get(&plan.session_id),
            Some(TurnState::Reserved { .. })
        ) {
            drop(turns);
            if let Ok(store) = Store::open() {
                let _ = self.publish_compaction_marker(
                    &store,
                    &plan.session_id,
                    Some(&marker),
                    "error",
                    Some("Compaction stopped".into()),
                    false,
                );
            }
            guard.defuse();
            return Ok(());
        }
        let host = self.clone();
        let session_id = plan.session_id.clone();
        let owned_marker = marker.clone();
        let handle = tokio::spawn(async move {
            let outcome = host
                .compaction_outcome(&session_id, &plan.session, &plan.snapshot)
                .await;
            if !host.owns_compaction(&session_id, &owned_marker.id).await {
                return;
            }
            if let Ok(store) = Store::open() {
                let (reseeded, settled) = match outcome {
                    Ok(reseed) => {
                        let was_reseeded = reseed.is_some();
                        let err = host.apply_compaction(&store, &session_id, reseed).err();
                        (was_reseeded && err.is_none(), err)
                    }
                    Err(error) => (false, Some(error)),
                };
                if let Some(error) = &settled {
                    eprintln!("orx up: compacting chat {session_id} before resuming it: {error:#}");
                }
                let (status, detail) = match settled {
                    Some(error) => ("error", Some(error.to_string())),
                    None => ("completed", None),
                };
                if host.owns_compaction(&session_id, &owned_marker.id).await {
                    if let Err(error) = host.publish_compaction_marker(
                        &store,
                        &session_id,
                        Some(&owned_marker),
                        status,
                        detail,
                        reseeded,
                    ) {
                        eprintln!("orx up: recording chat {session_id}'s compaction: {error:#}");
                    }
                }
            }
            let guard = {
                let mut turns = host.turns.lock().await;
                if !matches!(
                    turns.get(&session_id),
                    Some(TurnState::Active(active)) if active.message_id == owned_marker.id
                ) {
                    return;
                }
                turns.insert(session_id.clone(), TurnState::Reserved { turn_id: None });
                TurnGuard::adopt(&host, &session_id)
            };
            resume(host, guard).await;
        });
        turns.insert(
            plan.session_id.clone(),
            TurnState::Active(ActiveTurn {
                handle,
                message_id: marker.id.clone(),
                turn_id: format!("compact_{}", marker.id),
            }),
        );
        self.emit_busy(&plan.session_id, true, delegator);
        drop(turns);
        guard.defuse();
        Ok(())
    }

    pub async fn owns_compaction(&self, session_id: &str, message_id: &str) -> bool {
        matches!(
            self.turns.lock().await.get(session_id),
            Some(TurnState::Active(active)) if active.message_id == message_id
        )
    }

    async fn compaction_summary(
        &self,
        session: &StoredChatSession,
        harness: &dyn crate::harness::Harness,
        snapshot: &str,
    ) -> Result<String> {
        if crate::harness::caps(harness.id()).compaction_needs_model
            && session
                .model
                .as_deref()
                .is_none_or(|model| model.trim().is_empty())
        {
            return Err(anyhow!(
                "Select an OpenCode model before compacting this chat"
            ));
        }
        let prompt = format!("<orx-transcript>\n{snapshot}\n</orx-transcript>");
        let summary = harness
            .one_shot(crate::harness::OneShot {
                profile: session.profile_id.as_deref(),
                system: COMPACT_SYSTEM_PROMPT,
                prompt: &prompt,
                quality: crate::harness::OneShotQuality::Standard,
                model: session.model.as_deref(),
                timeout: COMPACT_SUMMARY_TIMEOUT,
            })
            .await
            .ok()
            .filter(|summary| !summary.trim().is_empty())
            .ok_or_else(|| anyhow!("{} could not summarize this chat", session.harness))?;
        Ok(format!(
            "<orx-compacted-context>\nThis chat was compacted. Use this summary of the conversation so far as prior context; do not repeat completed tool actions.\n\n{}\n</orx-compacted-context>",
            summary.trim()
        ))
    }

    pub fn publish_compaction_marker(
        &self,
        store: &Store,
        session_id: &str,
        previous: Option<&WireMessage>,
        status: &str,
        error: Option<String>,
        reseeded: bool,
    ) -> Result<WireMessage> {
        let mut message = match previous {
            Some(previous) => previous.clone(),
            None => WireMessage {
                id: format!("msg_{}", uuid::Uuid::new_v4()),
                role: "assistant".into(),
                parts: Vec::new(),
                created_at: now_ms(),
                completed_at: None,
                parent_id: None,
            },
        };
        let mut part = WirePart::tool(COMPACTED_TOOL, COMPACTED_TOOL, status, error);
        if reseeded && status == "completed" {
            if let Some(state) = part.state.as_mut() {
                state.input = Some(json!({ "reseeded": true }));
            }
        }
        message.parts = vec![part];
        message.completed_at = (status != "running").then(now_ms);
        let stored = StoredChatMessage {
            id: message.id.clone(),
            session_id: session_id.to_string(),
            role: "assistant".into(),
            parts_json: serde_json::to_value(&message.parts)?,
            created_at: message.created_at,
            completed_at: message.completed_at,
            parent_id: message.parent_id.clone(),
            base_native_session_id: None,
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: None,
        };
        if previous.is_some() {
            store.upsert_chat_message(&stored)?;
        } else {
            message.parent_id = store.upsert_chat_message_on_branch(&stored)?;
        }
        self.emit(UiEvent::ChatMessage(message_json(&message, session_id)));
        Ok(message)
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(tag = "behavior", rename_all = "lowercase")]
pub enum PermissionDecision {
    Allow {
        #[serde(rename = "updatedInput", skip_serializing_if = "Option::is_none")]
        updated_input: Option<Value>,
    },
    Deny {
        message: String,
    },
}

impl PermissionDecision {
    pub fn deny(message: impl Into<String>) -> Self {
        Self::Deny {
            message: message.into(),
        }
    }
}

pub struct PendingPermission {
    pub session_id: String,
    pub tx: Option<tokio::sync::oneshot::Sender<PermissionDecision>>,
    pub held: u64,
}

/// The card-less tier of plan-mode permission policy: `Some(decision)` where
/// the answer is unambiguous, `None` where the user must decide (a card).
///
/// Read-only Bash allows — the PreToolUse hook normally short-circuits these
/// before the permission tool ever fires; this keeps behavior right if the
/// hook wasn't wired. WebFetch/WebSearch are read-only research that plan mode
/// denies natively (verified on claude 2.1.197) — exactly what planning needs,
/// so allow. File edits DENY: with a permission tool configured the CLI
/// *delegates* plan mode's edit block to it (verified: an allow here creates
/// files mid-plan), so this branch IS the plan-mode safety, not dead defense.
pub fn plan_auto_policy(
    gate: &dyn PlanGate,
    tool_name: &str,
    tool_input: &Value,
) -> Option<PermissionDecision> {
    if tool_name == "Bash" {
        let readonly = tool_input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|command| gate.command_is_readonly(command));
        if readonly {
            return Some(PermissionDecision::Allow {
                updated_input: Some(tool_input.clone()),
            });
        }
        return None;
    }
    match tool_name {
        "WebFetch" | "WebSearch" => Some(PermissionDecision::Allow {
            updated_input: Some(tool_input.clone()),
        }),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => Some(PermissionDecision::deny(
            "File edits are blocked in plan mode. Present your plan with the \
             ExitPlanMode tool so the user can approve it before implementation.",
        )),
        _ => None,
    }
}

pub struct PendingGuard {
    pub host: Arc<TurnHost>,
    pub session_id: String,
    pub prompt_id: String,
    pub held: u64,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        {
            let mut pending = self.host.pending_permissions.lock().unwrap();
            if pending
                .get(&self.prompt_id)
                .is_some_and(|entry| entry.held != self.held)
            {
                return;
            }
            let saving = pending
                .remove(&self.prompt_id)
                .is_some_and(|entry| entry.tx.is_none());
            if saving {
                return;
            }
        }
        if crate::keep::handing_off() {
            return;
        }
        if let Ok(Some(msg)) = mark_prompt_resolved(
            &self.host.msg_write,
            &self.session_id,
            &self.prompt_id,
            None,
        ) {
            self.host
                .emit(UiEvent::ChatMessage(message_json(&msg, &self.session_id)));
        }
    }
}

const TURN_ENDED: &str = "the turn this approval belonged to has already ended";

const RESUMING_TURN_WAIT: Duration = Duration::from_secs(30);

pub enum Posted {
    Held(HeldPermission),
    Refused(PermissionDecision),
}

pub struct HeldPermission {
    pub rx: tokio::sync::oneshot::Receiver<PermissionDecision>,
    pub _guard: PendingGuard,
}

impl HeldPermission {
    pub async fn decision(self) -> PermissionDecision {
        self.wait(BRIDGE_ANSWER_TIMEOUT).await.unwrap_or_else(|| {
            PermissionDecision::deny(
                "No one answered this approval within 55 minutes; treat it as denied \
                 and wrap up the turn cleanly.",
            )
        })
    }

    pub async fn wait(mut self, timeout: std::time::Duration) -> Option<PermissionDecision> {
        let result = match tokio::time::timeout(timeout, &mut self.rx).await {
            Ok(result) => result,
            Err(_) => {
                if self
                    ._guard
                    .host
                    .take_pending_permission(&self._guard.prompt_id)
                    .is_some()
                {
                    return None;
                }
                self.rx.await
            }
        };
        Some(result.unwrap_or_else(|_| PermissionDecision::deny("the approval was cancelled")))
    }
}

const WAKE_COMPACT_SHARE: f64 = 0.70;

const COLD_COMPACT_MIN_TOKENS: u64 = 200_000;

pub trait TurnObserver: Send + Sync {
    fn has_queued(&self, session_id: &str) -> bool;
    fn claim_unless_queued(&self, session_id: &str, claim: &mut dyn FnMut() -> bool) -> bool;
    fn queued_sessions(&self) -> Vec<String>;
    fn dispatching(&self, session_id: &str) -> bool;
    fn moves_waiting(&self) -> bool;
    fn drains_queue(&self, host: &TurnHost, session_id: &str) -> bool;
    fn queue_changed(&self, host: &TurnHost, session_id: &str);
    fn refresh_queue(&self, host: &TurnHost, session_id: &str, store: &Store) -> Result<()>;
    fn block_queued(&self, payload_json: &Value, reason: &str) -> Result<Value>;
    fn resume_queues(self: Arc<Self>, host: &Arc<TurnHost>);
    fn drain(self: Arc<Self>, host: Arc<TurnHost>, session_id: String) -> BoxFuture<'static, ()>;
    fn slot_passed(
        self: Arc<Self>,
        host: Arc<TurnHost>,
        session_id: String,
        next: SlotHolder,
    ) -> BoxFuture<'static, ()>;
    fn continuation(
        self: Arc<Self>,
        host: Arc<TurnHost>,
        session_id: String,
    ) -> BoxFuture<'static, ()>;
    fn apply_project_moves(self: Arc<Self>, host: Arc<TurnHost>) -> BoxFuture<'static, ()>;
    fn usage(
        self: Arc<Self>,
        host: &Arc<TurnHost>,
        harness: &str,
        profile: Option<&str>,
        hold: UsageHold,
    );
    fn set_plan_mode(
        self: Arc<Self>,
        host: Arc<TurnHost>,
        session_id: String,
        plan_mode: bool,
    ) -> BoxFuture<'static, Result<Option<StoredChatSession>>>;
    fn steer(
        self: Arc<Self>,
        host: Arc<TurnHost>,
        session_id: String,
        text: String,
        shown: Option<OrxDisplay>,
    ) -> BoxFuture<'static, Result<()>>;
    fn reports(&self) -> &dyn UsageReports;
    fn turn_progressed(&self, store: &Store, turn_id: &str);
    fn capture(&self, event: &str, properties: Value);
    fn retry_outbox(&self);
}

pub trait PlanGate: Send + Sync {
    fn command_is_readonly(&self, command: &str) -> bool;
}

pub enum UsageHold {
    Hold { reset_at: i64, since: i64 },
    Lift,
}

pub struct TurnHost {
    pub harnesses: Arc<Mutex<Option<(std::time::Instant, Value)>>>,
    pub opencode: Arc<AgentHost>,
    pub codex: Arc<crate::codex::CodexHost>,
    pub claude: Arc<crate::claude::ClaudeHost>,
    pub acp: Arc<crate::acp::host::Host>,
    pub http: reqwest::Client,
    pub events: broadcast::Sender<UiEvent>,
    pub turns: Mutex<HashMap<String, TurnState>>,
    durable_turns: std::sync::Mutex<HashMap<String, String>>,
    pub exiting: std::sync::atomic::AtomicBool,
    pub deleting_sessions: Arc<std::sync::Mutex<HashSet<String>>>,
    pub respond_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub msg_write: std::sync::Mutex<()>,
    pub(crate) prompt_answered: tokio::sync::broadcast::Sender<String>,
    pub pending_permissions: std::sync::Mutex<HashMap<String, PendingPermission>>,
    permission_review_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub gate_tokens: std::sync::Mutex<HashMap<String, GateToken>>,
    pub plan_changes: std::sync::Mutex<HashMap<String, (u64, bool)>>,
    pub permission_changes: std::sync::Mutex<HashMap<String, (u64, String)>>,
    bridge_prompted: std::sync::Mutex<HashSet<String>>,
    pub up_port: std::sync::OnceLock<u16>,
    pub queue_persistence: std::sync::Mutex<()>,
    pub steering: std::sync::Mutex<HashMap<String, SteerSink>>,
    pub pending_steers: std::sync::Mutex<HashMap<String, Vec<SteerMessage>>>,
    pub last_steered_at: std::sync::Mutex<HashMap<String, i64>>,
    resumable: std::sync::Mutex<HashMap<String, adoption::Resumable>>,
    pub stopped: std::sync::Mutex<HashSet<String>>,
    pub observer: Arc<dyn TurnObserver>,
    pub plan_gate: Arc<dyn PlanGate>,
}

pub struct ActiveTurn {
    pub handle: tokio::task::JoinHandle<()>,
    pub message_id: String,
    pub turn_id: String,
}

pub struct GateToken {
    pub value: String,
    pub plan_mode: bool,
    pub bypass: bool,
}

pub enum TurnState {
    Reserved { turn_id: Option<String> },
    Switching,
    Draining,
    Active(ActiveTurn),
    Cancelling,
}

pub struct SteerReceiver {
    pub rx: mpsc::UnboundedReceiver<SteerMessage>,
    pub host: Arc<TurnHost>,
    pub session_id: String,
    pub(crate) _route: Option<SteerRoute>,
}

impl SteerReceiver {
    pub async fn recv(&mut self) -> Option<SteerMessage> {
        self.rx.recv().await
    }
}

impl Drop for SteerReceiver {
    fn drop(&mut self) {
        self.rx.close();
        while let Ok(message) = self.rx.try_recv() {
            self.host.release_steer(&self.session_id, &message.id);
        }
    }
}

pub struct SteerSink {
    pub tx: mpsc::UnboundedSender<SteerMessage>,
    pub settings: TurnSettings,
}

#[derive(Clone, Default)]
pub struct TurnSettings {
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub plan_mode: bool,
    pub reasoning_level: Option<String>,
}

impl TurnSettings {
    pub fn of(ctx: &TurnCtx) -> Self {
        Self {
            model: ctx.model.clone(),
            service_tier: ctx.service_tier.clone(),
            permission_mode: ctx
                .permission_mode
                .and_then(|mode| crate::harness::permission_id_for_mode(&ctx.harness, mode)),
            plan_mode: ctx.plan_mode,
            reasoning_level: ctx.reasoning_level.clone(),
        }
    }

    pub fn accept(&self, overrides: &TurnOverrides) -> bool {
        let matches = |sent: Option<&str>, running: Option<&str>| {
            sent.filter(|value| !value.is_empty())
                .is_none_or(|value| running == Some(value))
        };
        (!overrides.clear_model || self.model.is_none())
            && matches(overrides.model.as_deref(), self.model.as_deref())
            && matches(
                overrides.service_tier.as_deref(),
                self.service_tier.as_deref(),
            )
            && matches(
                overrides.permission_mode.as_deref(),
                self.permission_mode.as_deref(),
            )
            && matches(
                overrides.reasoning_level.as_deref(),
                Some(
                    self.reasoning_level
                        .as_deref()
                        .unwrap_or(crate::harness::REASONING_DEFAULT_ID),
                ),
            )
            && overrides
                .plan_mode
                .is_none_or(|mode| mode == self.plan_mode)
    }

    pub fn accept_queued(&self, session: &StoredChatSession, overrides: &TurnOverrides) -> bool {
        let effective = TurnOverrides {
            model: if overrides.clear_model {
                None
            } else {
                overrides
                    .model
                    .clone()
                    .filter(|value| !value.is_empty())
                    .or_else(|| session.model.clone().filter(|value| !value.is_empty()))
            },
            clear_model: overrides.clear_model,
            service_tier: overrides
                .service_tier
                .clone()
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    session
                        .service_tier
                        .clone()
                        .filter(|value| !value.is_empty())
                }),
            permission_mode: overrides
                .permission_mode
                .clone()
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    session
                        .permission_mode
                        .clone()
                        .filter(|value| !value.is_empty())
                }),
            permission_revision: overrides.permission_revision,
            plan_mode: Some(overrides.plan_mode.unwrap_or(session.plan_mode)),
            plan_revision: overrides.plan_revision,
            reasoning_level: overrides
                .reasoning_level
                .clone()
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    session
                        .reasoning_level
                        .clone()
                        .filter(|value| !value.is_empty())
                }),
        };
        self.accept(&effective)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnSubmission {
    Started(String),
    Queued(String),
    QueuedExisting(String),
    Existing(String),
    NotStarted,
}

pub struct ResumeCompaction {
    pub session_id: String,
    pub session: StoredChatSession,
    pub snapshot: String,
}

pub struct TurnGuard {
    pub host: Arc<TurnHost>,
    pub session_id: String,
    pub armed: bool,
}

pub struct SessionDeletionLease {
    pub deleting: Arc<std::sync::Mutex<HashSet<String>>>,
    pub session_id: String,
}

impl Drop for SessionDeletionLease {
    fn drop(&mut self) {
        self.deleting.lock().unwrap().remove(&self.session_id);
    }
}

impl TurnGuard {
    pub fn adopt(host: &Arc<TurnHost>, session_id: &str) -> Self {
        Self {
            host: host.clone(),
            session_id: session_id.to_string(),
            armed: true,
        }
    }

    pub async fn claim(
        host: &Arc<TurnHost>,
        session_id: &str,
        overrides: Option<&mut TurnOverrides>,
    ) -> Option<Self> {
        if host.deleting_sessions.lock().unwrap().contains(session_id) {
            return None;
        }
        let mut turns = host.turns.lock().await;
        if host.deleting_sessions.lock().unwrap().contains(session_id)
            || turns.contains_key(session_id)
        {
            return None;
        }
        if !host.claim_durable_turn(session_id) {
            return None;
        }
        turns.insert(
            session_id.to_string(),
            TurnState::Reserved { turn_id: None },
        );
        if let Some(overrides) = overrides {
            let mut plan_changes = host.plan_changes.lock().unwrap();
            let mut permission_changes = host.permission_changes.lock().unwrap();
            stamp_turn_revisions(
                overrides,
                session_id,
                &mut plan_changes,
                &mut permission_changes,
            );
        }
        Some(Self {
            host: host.clone(),
            session_id: session_id.to_string(),
            armed: true,
        })
    }

    pub async fn claim_idle(
        host: &Arc<TurnHost>,
        session_id: &str,
        reservation: TurnState,
    ) -> Option<Self> {
        if host.deleting_sessions.lock().unwrap().contains(session_id) {
            return None;
        }
        let mut turns = host.turns.lock().await;
        let mut reservation = Some(reservation);
        let claimed = host.observer.claim_unless_queued(session_id, &mut || {
            let Some(state) = reservation.take() else {
                return false;
            };
            if host.deleting_sessions.lock().unwrap().contains(session_id)
                || turns.contains_key(session_id)
                || (matches!(state, TurnState::Reserved { .. })
                    && host.stopped.lock().unwrap().contains(session_id))
            {
                return false;
            }
            if !host.claim_durable_turn(session_id) {
                return false;
            }
            turns.insert(session_id.to_string(), state);
            true
        });
        if !claimed {
            return None;
        }
        Some(Self {
            host: host.clone(),
            session_id: session_id.to_string(),
            armed: true,
        })
    }

    pub fn defuse(mut self) {
        self.armed = false;
    }

    pub async fn release(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let claude = self.host.claude.live(&self.session_id).await;
        let delegator = Store::open()
            .ok()
            .and_then(|store| TurnHost::delegator(&store, &self.session_id));
        let next = {
            let mut turns = self.host.turns.lock().await;
            if !matches!(
                turns.get(&self.session_id),
                Some(TurnState::Reserved { .. } | TurnState::Switching)
            ) {
                return;
            }
            let drains = self.host.drains_queue(&self.session_id);
            let next = self
                .host
                .pass_slot(&mut turns, &self.session_id, drains, claude.as_deref());
            self.host
                .emit_busy(&self.session_id, next != SlotHolder::None, delegator);
            next
        };
        self.host.start_slot_holder(&self.session_id, next).await;
    }
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let host = self.host.clone();
        let session_id = self.session_id.clone();
        tokio::spawn(async move { TurnGuard::adopt(&host, &session_id).release().await });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SlotHolder {
    Queue,
    HeldReply,
    None,
}

pub(crate) struct SteerRoute {
    pub host: Arc<TurnHost>,
    pub session_id: String,
    pub tx: mpsc::UnboundedSender<SteerMessage>,
}

impl Drop for SteerRoute {
    fn drop(&mut self) {
        let removed = {
            let mut steering = self.host.steering.lock().unwrap();
            if steering
                .get(&self.session_id)
                .is_some_and(|sink| sink.tx.same_channel(&self.tx))
            {
                steering.remove(&self.session_id);
                true
            } else {
                false
            }
        };
        if removed && self.host.has_queued(&self.session_id) {
            self.host.emit_queued(&self.session_id);
        }
    }
}

impl TurnHost {
    pub fn drain_queue(self: &Arc<Self>, session_id: &str) -> BoxFuture<'static, ()> {
        self.observer
            .clone()
            .drain(self.clone(), session_id.to_string())
    }

    pub fn drains_queue(&self, session_id: &str) -> bool {
        self.observer.drains_queue(self, session_id)
    }

    pub async fn start_slot_holder(self: &Arc<Self>, session_id: &str, next: SlotHolder) {
        self.observer
            .clone()
            .slot_passed(self.clone(), session_id.to_string(), next)
            .await
    }

    pub fn emit_queued(&self, session_id: &str) {
        self.observer.queue_changed(self, session_id)
    }

    pub fn has_queued(&self, session_id: &str) -> bool {
        self.observer.has_queued(session_id)
    }

    pub fn refresh_persisted_queue(&self, session_id: &str) -> Result<()> {
        let _mutation = self.queue_persistence.lock().unwrap();
        self.refresh_persisted_queue_locked(session_id, &Store::open()?)
    }

    pub fn refresh_persisted_queue_locked(&self, session_id: &str, store: &Store) -> Result<()> {
        self.observer.refresh_queue(self, session_id, store)
    }

    pub fn resume_persisted_queues(self: &Arc<Self>) {
        self.observer.clone().resume_queues(self)
    }

    pub async fn record_continuation(self: &Arc<Self>, session_id: &str) {
        self.observer
            .clone()
            .continuation(self.clone(), session_id.to_string())
            .await
    }

    pub async fn set_plan_mode(
        self: &Arc<Self>,
        session_id: &str,
        plan_mode: bool,
    ) -> Result<Option<StoredChatSession>> {
        self.observer
            .clone()
            .set_plan_mode(self.clone(), session_id.to_string(), plan_mode)
            .await
    }

    pub fn new(
        opencode: Arc<AgentHost>,
        codex: Arc<crate::codex::CodexHost>,
        claude: Arc<crate::claude::ClaudeHost>,
        observer: Arc<dyn TurnObserver>,
        plan_gate: Arc<dyn PlanGate>,
    ) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            harnesses: Arc::new(Mutex::new(None)),
            opencode,
            codex,
            claude,
            acp: Arc::new(crate::acp::host::Host::new(events.clone())),
            http: crate::net::loopback_client()
                .build()
                .expect("loopback http client"),
            events,
            turns: Mutex::new(HashMap::new()),
            durable_turns: std::sync::Mutex::new(HashMap::new()),
            exiting: std::sync::atomic::AtomicBool::new(false),
            deleting_sessions: Arc::new(std::sync::Mutex::new(HashSet::new())),
            respond_locks: Mutex::new(HashMap::new()),
            msg_write: std::sync::Mutex::new(()),
            prompt_answered: tokio::sync::broadcast::channel(16).0,
            pending_permissions: std::sync::Mutex::new(HashMap::new()),
            permission_review_locks: Mutex::new(HashMap::new()),
            gate_tokens: std::sync::Mutex::new(HashMap::new()),
            plan_changes: std::sync::Mutex::new(HashMap::new()),
            permission_changes: std::sync::Mutex::new(HashMap::new()),
            bridge_prompted: std::sync::Mutex::new(HashSet::new()),
            up_port: std::sync::OnceLock::new(),
            queue_persistence: std::sync::Mutex::new(()),
            steering: std::sync::Mutex::new(HashMap::new()),
            pending_steers: std::sync::Mutex::new(HashMap::new()),
            last_steered_at: std::sync::Mutex::new(HashMap::new()),
            resumable: std::sync::Mutex::new(HashMap::new()),
            stopped: std::sync::Mutex::new(HashSet::new()),
            observer,
            plan_gate,
        }
    }

    pub fn set_up_port(&self, port: u16) {
        let _ = self.up_port.set(port);
        self.opencode.set_up_port(port);
        self.acp.set_up_port(port);
    }

    pub fn is_deleting(&self, session_id: &str) -> bool {
        self.deleting_sessions.lock().unwrap().contains(session_id)
    }

    pub fn up_port(&self) -> Option<u16> {
        self.up_port.get().copied()
    }

    pub fn mint_gate_token(&self, session_id: &str, plan_mode: bool, bypass: bool) -> String {
        let token = uuid::Uuid::new_v4().to_string();
        self.gate_tokens.lock().unwrap().insert(
            session_id.to_string(),
            GateToken {
                value: token.clone(),
                plan_mode,
                bypass,
            },
        );
        token
    }

    pub fn restore_gate_token(&self, session_id: &str, token: &str, plan_mode: bool, bypass: bool) {
        self.gate_tokens.lock().unwrap().insert(
            session_id.to_string(),
            GateToken {
                value: token.to_string(),
                plan_mode,
                bypass,
            },
        );
    }

    pub fn bridge_prompted(&self, session_id: &str) -> bool {
        self.bridge_prompted.lock().unwrap().contains(session_id)
    }

    pub fn take_bridge_prompted(&self, session_id: &str) -> bool {
        self.bridge_prompted.lock().unwrap().remove(session_id)
    }

    pub async fn request_permission(
        self: &Arc<Self>,
        session_id: &str,
        token: &str,
        tool_name: &str,
        tool_input: Value,
        tool_use_id: Option<&str>,
    ) -> Result<PermissionDecision> {
        // The endpoint grants tool permissions, so unlike the rest of the
        // localhost API it authenticates: the bridge must echo the token its
        // child was spawned with.
        let plan_mode = match self.gate_tokens.lock().unwrap().get(session_id) {
            Some(gate) if gate.value == token => gate.plan_mode,
            _ => return Err(anyhow!("unknown or stale gate token")),
        };
        if !self.is_busy(session_id).await && !self.turn_resuming(session_id).await? {
            return Ok(PermissionDecision::deny(TURN_ENDED));
        }

        if plan_mode {
            if let Some(decision) = plan_auto_policy(&*self.plan_gate, tool_name, &tool_input) {
                return Ok(decision);
            }
        }

        let review_lock = self
            .permission_review_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _review = review_lock.lock().await;

        if tool_name == "AskUserQuestion" {
            if let Some(questions) = tool_input
                .get("questions")
                .and_then(Value::as_array)
                .filter(|q| !q.is_empty())
            {
                let mut cards = Vec::with_capacity(questions.len());
                for (index, question) in questions.iter().enumerate() {
                    let input = json!({ "questions": [question] });
                    let prompt_id = tool_use_id.map(|id| format!("perm_{id}_{index}"));
                    match self
                        .post_permission(session_id, token, tool_name, input, prompt_id)
                        .await?
                    {
                        Posted::Held(card) => cards.push(card),
                        Posted::Refused(decision) => return Ok(decision),
                    }
                }
                let mut answers = serde_json::Map::new();
                for card in cards {
                    match card.decision().await {
                        PermissionDecision::Allow {
                            updated_input: Some(input),
                        } => {
                            let returned =
                                input.get("answers").and_then(Value::as_object).ok_or_else(
                                    || anyhow!("question response did not contain answers"),
                                )?;
                            answers.extend(returned.clone());
                        }
                        decision => return Ok(decision),
                    }
                }
                if answers.is_empty() {
                    return Ok(PermissionDecision::deny(
                        crate::harness::SKIPPED_QUESTION_MESSAGE,
                    ));
                }
                let mut input = tool_input.clone();
                input["answers"] = Value::Object(answers);
                return Ok(PermissionDecision::Allow {
                    updated_input: Some(input),
                });
            }
        }
        let prompt_id = tool_use_id.map(|id| format!("perm_{id}"));
        Ok(
            match self
                .post_permission(session_id, token, tool_name, tool_input, prompt_id)
                .await?
            {
                Posted::Held(card) => card.decision().await,
                Posted::Refused(decision) => decision,
            },
        )
    }

    async fn turn_resuming(&self, session_id: &str) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + RESUMING_TURN_WAIT;
        loop {
            if self.is_busy(session_id).await {
                return Ok(true);
            }
            let store = Store::open()?;
            let resumable = match store.latest_chat_turn(session_id)? {
                Some(turn) if turn.state == "running" => {
                    store.chat_turn_checkpoint(&turn.id)?.is_some()
                }
                _ => false,
            };
            if !resumable || tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn post_permission(
        self: &Arc<Self>,
        session_id: &str,
        token: &str,
        tool_name: &str,
        tool_input: Value,
        prompt_id: Option<String>,
    ) -> Result<Posted> {
        let gate_is_current = self
            .gate_tokens
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|gate| gate.value == token);
        if !gate_is_current || !self.is_busy(session_id).await {
            return Ok(Posted::Refused(PermissionDecision::deny(TURN_ENDED)));
        }

        let prompt_id = prompt_id.unwrap_or_else(|| format!("perm_{}", uuid::Uuid::new_v4()));
        if let Some(shown) = Store::open()?.get_chat_message(&format!("msg_{prompt_id}"))? {
            return self.take_over_card(session_id, &prompt_id, shown);
        }
        let prompt = if tool_name == "ExitPlanMode" {
            WirePrompt {
                kind: "plan".into(),
                plan: Some(
                    tool_input
                        .get("plan")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ),
                native_id: Some(prompt_id.clone()),
                ..Default::default()
            }
        } else if let Some(question) = crate::harness::question_prompt(tool_name, Some(&tool_input))
            .filter(|q| !q.options.is_empty())
        {
            WirePrompt {
                native_id: Some(prompt_id.clone()),
                tool_input: Some(tool_input),
                ..question
            }
        } else {
            WirePrompt {
                kind: "permission".into(),
                tool: Some(tool_name.to_string()),
                tool_input: Some(tool_input),
                native_id: Some(prompt_id.clone()),
                ..Default::default()
            }
        };

        let is_question = prompt.kind == "question";
        if is_question && crate::chat::swarm::is_swarm_member_session(session_id)? {
            return Ok(Posted::Refused(PermissionDecision::deny(
                crate::chat::swarm::SWARM_MEMBER_NO_BLOCKING_QUESTION,
            )));
        }
        let held = self.post_held_card(session_id, prompt_id, prompt).await?;
        if !is_question {
            self.bridge_prompted
                .lock()
                .unwrap()
                .insert(session_id.to_string());
        }
        Ok(Posted::Held(held))
    }

    pub async fn post_held_card(
        self: &Arc<Self>,
        session_id: &str,
        prompt_id: String,
        prompt: WirePrompt,
    ) -> Result<HeldPermission> {
        let held = self.hold_card(session_id, prompt_id.clone());
        self.post_card(session_id, &prompt_id, prompt).await?;
        Ok(held)
    }

    pub async fn post_card(
        self: &Arc<Self>,
        session_id: &str,
        prompt_id: &str,
        prompt: WirePrompt,
    ) -> Result<()> {
        let mut msg = WireMessage {
            id: format!("msg_{prompt_id}"),
            role: "assistant".into(),
            parts: vec![WirePart::prompt(prompt_id.to_string(), prompt)],
            created_at: now_ms(),
            completed_at: None,
            parent_id: None,
        };
        msg.parent_id = Store::open()?.upsert_chat_message_on_branch(&StoredChatMessage {
            id: msg.id.clone(),
            session_id: session_id.to_string(),
            role: "assistant".into(),
            parts_json: serde_json::to_value(&msg.parts)?,
            created_at: msg.created_at,
            completed_at: msg.completed_at,
            parent_id: None,
            base_native_session_id: None,
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: None,
        })?;
        self.emit(UiEvent::ChatMessage(message_json(&msg, session_id)));
        self.emit_session(Store::open()?.get_chat_session(session_id)?)
            .await;
        Ok(())
    }

    pub fn latest_open_card_prompt(
        &self,
        session_id: &str,
        kind: &str,
    ) -> Result<Option<WirePrompt>> {
        let store = Store::open()?;
        let messages = store.list_chat_messages(session_id)?;
        for stored in messages.iter().rev() {
            if stored.role != "assistant" {
                continue;
            }
            for part in stored_to_wire(stored).parts.into_iter().rev() {
                if part.kind == "prompt" {
                    if let Some(prompt) = part.prompt {
                        if !prompt.resolved && prompt.kind == kind {
                            return Ok(Some(prompt));
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    pub async fn upsert_open_card(
        self: &Arc<Self>,
        session_id: &str,
        new_prompt_id: &str,
        prompt: WirePrompt,
    ) -> Result<bool> {
        let store = Store::open()?;
        let messages = store.list_chat_messages(session_id)?;
        for stored in messages.into_iter().rev() {
            if stored.role != "assistant" {
                continue;
            }
            let mut msg = stored_to_wire(&stored);
            let mut updated = false;
            for part in msg.parts.iter_mut().rev() {
                if part.kind == "prompt" {
                    if let Some(existing) = part.prompt.as_ref() {
                        if !existing.resolved && existing.kind == prompt.kind {
                            part.prompt = Some(prompt.clone());
                            updated = true;
                            break;
                        }
                    }
                }
            }
            if updated {
                let next = StoredChatMessage {
                    parts_json: serde_json::to_value(&msg.parts)?,
                    ..stored
                };
                store.upsert_chat_message(&next)?;
                self.emit(UiEvent::ChatMessage(message_json(&msg, session_id)));
                self.emit_session(store.get_chat_session(session_id)?).await;
                return Ok(true);
            }
        }
        drop(store);
        self.post_card(session_id, new_prompt_id, prompt).await?;
        Ok(false)
    }

    fn take_over_card(
        self: &Arc<Self>,
        session_id: &str,
        prompt_id: &str,
        shown: StoredChatMessage,
    ) -> Result<Posted> {
        if shown.session_id != session_id {
            return Err(anyhow!("approval {prompt_id} belongs to another chat"));
        }
        let parts: Vec<WirePart> = Deserialize::deserialize(&shown.parts_json)?;
        let Some(prompt) = parts.iter().find_map(|part| part.prompt.as_ref()) else {
            return Err(anyhow!("message msg_{prompt_id} holds no approval"));
        };
        if prompt.resolved {
            return Ok(Posted::Refused(PermissionDecision::deny(
                "The user answered this request while orx restarted, and the answer was lost. \
                 Ask for it again.",
            )));
        }
        if prompt.kind != "question" {
            self.bridge_prompted
                .lock()
                .unwrap()
                .insert(session_id.to_string());
        }
        Ok(Posted::Held(
            self.hold_card(session_id, prompt_id.to_string()),
        ))
    }

    fn hold_card(self: &Arc<Self>, session_id: &str, prompt_id: String) -> HeldPermission {
        static NEXT_HELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let held = NEXT_HELD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.pending_permissions.lock().unwrap().insert(
            prompt_id.clone(),
            PendingPermission {
                session_id: session_id.to_string(),
                tx: Some(tx),
                held,
            },
        );
        HeldPermission {
            rx,
            _guard: PendingGuard {
                host: self.clone(),
                session_id: session_id.to_string(),
                prompt_id,
                held,
            },
        }
    }

    fn take_pending_permission(
        &self,
        prompt_id: &str,
    ) -> Option<tokio::sync::oneshot::Sender<PermissionDecision>> {
        let mut pending = self.pending_permissions.lock().unwrap();
        pending.get(prompt_id)?.tx.as_ref()?;
        pending.remove(prompt_id)?.tx
    }

    pub fn settle_permission(&self, prompt_id: &str, decision: PermissionDecision) -> Result<()> {
        let tx = self
            .take_pending_permission(prompt_id)
            .ok_or_else(|| anyhow!("this approval is no longer pending"))?;
        let _ = tx.send(decision);
        Ok(())
    }

    pub fn has_pending_permission(&self, session_id: &str) -> bool {
        self.pending_permissions
            .lock()
            .unwrap()
            .values()
            .any(|p| p.session_id == session_id)
    }

    fn cancel_pending_permissions(&self, session_id: &str) {
        let drained: Vec<_> = {
            let mut map = self.pending_permissions.lock().unwrap();
            map.extract_if(|_, p| p.session_id == session_id && p.tx.is_some())
                .filter_map(|(_, p)| p.tx)
                .collect()
        };
        for tx in drained {
            let _ = tx.send(PermissionDecision::deny("the turn was interrupted"));
        }
    }

    pub async fn respond_lock(&self, session_id: &str) -> Arc<Mutex<()>> {
        self.respond_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<UiEvent> {
        self.events.subscribe()
    }

    pub fn emit(&self, event: UiEvent) {
        let _ = self.events.send(event);
    }

    pub fn delegator(store: &Store, session_id: &str) -> Option<String> {
        store.delegation(session_id).ok()?.parent
    }

    pub fn emit_busy(&self, session_id: &str, busy: bool, delegator: Option<String>) {
        self.emit(UiEvent::ChatBusy {
            session_id: session_id.into(),
            busy,
        });
        if let Some(parent) = delegator {
            self.emit(UiEvent::ChatBackground { session_id: parent });
        }
    }

    pub fn emit_event(&self, event: impl Into<UiEvent>) {
        self.emit(event.into());
    }

    pub async fn shutdown_harnesses(&self) {
        self.opencode.shutdown().await;
        self.codex.shutdown().await;
        self.claude.shutdown().await;
        self.acp.shutdown().await;
    }

    pub async fn remove_harness_install(
        &self,
        store: Store,
        harness: &str,
        removal: impl std::future::Future<Output = Result<()>>,
    ) -> Result<bool> {
        let key = crate::harness::managed::removable_key(harness)?;
        let turns = self.turns.lock().await;
        let sessions = store.chat_session_ids_for_agent(harness, &key)?;
        for session in &sessions {
            if turns.contains_key(session) || store.chat_turn_leased(session)? {
                return Ok(false);
            }
        }
        for session in &sessions {
            self.acp.stop(session).await;
        }
        removal.await?;
        Ok(true)
    }

    pub async fn busy_sessions(&self) -> Vec<String> {
        self.turns.lock().await.keys().cloned().collect()
    }

    pub async fn waiting_on(&self) -> Result<HashMap<String, Background>> {
        let background = self.claude.background_tasks().await;
        let busy = self.busy_sessions().await;
        let store = Store::open()?;

        let mut active: HashMap<String, i64> = background
            .iter()
            .map(|(id, (_, since))| (id.clone(), *since))
            .collect();
        for id in busy {
            let started = store
                .latest_chat_turn(&id)?
                .map_or_else(crate::store::now_ms, |turn| turn.created_at);
            let first = active.entry(id).or_insert(started);
            *first = (*first).min(started);
        }

        let mut delegates: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut queue: Vec<String> = active.keys().cloned().collect();
        while let Some(id) = queue.pop() {
            let Some(parent) = store.delegation(&id)?.parent else {
                continue;
            };
            let since = active[&id];
            delegates.entry(parent.clone()).or_default().insert(id);
            match active.get_mut(&parent) {
                Some(first) if *first <= since => {}
                Some(first) => {
                    *first = since;
                    queue.push(parent);
                }
                None => {
                    active.insert(parent.clone(), since);
                    queue.push(parent);
                }
            }
        }

        let waiting: HashSet<&String> = background.keys().chain(delegates.keys()).collect();
        waiting
            .into_iter()
            .map(|id| {
                let own = background
                    .get(id)
                    .map(|(tasks, _)| tasks.as_slice())
                    .unwrap_or_default();
                let mut tasks: Vec<BackgroundTask> = own
                    .iter()
                    .map(|(task, description)| BackgroundTask {
                        id: task.clone(),
                        name: description.clone(),
                        chat: None,
                    })
                    .collect();
                for delegate in delegates.get(id).into_iter().flatten() {
                    let title = store
                        .get_chat_session(delegate)?
                        .and_then(|chat| chat.title);
                    tasks.push(BackgroundTask {
                        id: delegate.clone(),
                        name: title.unwrap_or_default(),
                        chat: Some(true),
                    });
                }
                let entry = Background {
                    count: tasks.len(),
                    since: active[id],
                    tasks,
                };
                Ok((id.clone(), entry))
            })
            .collect()
    }

    pub async fn stop_background(self: &Arc<Self>, chat_id: &str, task_id: &str) -> Result<bool> {
        let store = Store::open()?;
        if store.delegation(task_id)?.parent.as_deref() != Some(chat_id) {
            return self.claude.stop_task(chat_id, task_id).await;
        }
        let interrupted = self.interrupt_and_hold(task_id).await?;
        if interrupted {
            news::mark_told(&store, chat_id, task_id)?;
        }
        let stopped = interrupted || self.claude.interrupt_background(task_id).await;
        let below = self.stop_delegates(task_id).await?;
        Ok(stopped || !below.is_empty())
    }

    pub fn pending_permission_count(&self) -> usize {
        self.pending_permissions.lock().unwrap().len()
    }

    pub async fn interrupt_all(self: &Arc<Self>) {
        let sessions = self.busy_sessions().await;
        futures::future::join_all(sessions.iter().map(|session_id| self.interrupt(session_id)))
            .await;
    }

    pub async fn stop_for_shutdown(self: &Arc<Self>) {
        let sessions = self.busy_sessions().await;
        let stops = sessions.iter().map(|session_id| async move {
            if let Err(error) = self.stop_turn(session_id, StopMode::Shutdown).await {
                eprintln!("orx up: failed to stop turn {session_id} for shutdown: {error}");
            }
        });
        futures::future::join_all(stops).await;
    }

    pub async fn is_busy(&self, session_id: &str) -> bool {
        self.turns.lock().await.contains_key(session_id)
    }

    pub async fn while_idle<T>(
        &self,
        session_ids: &[String],
        f: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let turns = self.turns.lock().await;
        for session_id in session_ids {
            if turns.contains_key(session_id) || Store::open()?.chat_turn_leased(session_id)? {
                return Err(anyhow!(
                    "Wait for the running chats to finish, then try again."
                ));
            }
        }
        f()
    }

    pub async fn stop_admitting_unless_restart_stops(&self) -> bool {
        let turns = self.turns.lock().await;
        let idle = self.restart_stops(&turns).is_empty();
        if idle {
            self.stop_admitting();
        }
        idle
    }

    pub async fn stopped_by_restart(&self) -> HashSet<String> {
        let turns = self.turns.lock().await;
        self.restart_stops(&turns)
    }

    fn restart_stops(&self, turns: &HashMap<String, TurnState>) -> HashSet<String> {
        let mut sessions: HashSet<String> = turns.keys().cloned().collect();
        sessions.extend(self.observer.queued_sessions());
        sessions.extend(
            self.pending_permissions
                .lock()
                .unwrap()
                .values()
                .map(|pending| pending.session_id.clone()),
        );
        let survivors = adoption::Survivors::now();
        sessions.retain(|session_id| !survivors.resume(session_id, turns.get(session_id)));
        sessions
    }

    pub async fn hand_off(self: &Arc<Self>) {
        self.stop_admitting();
        let stopped = self.stopped_by_restart().await;

        let stops = stopped.iter().map(|session_id| async move {
            if let Err(error) = self.stop_turn(session_id, StopMode::Shutdown).await {
                eprintln!("orx up: failed to stop turn {session_id} for a restart: {error}");
            }
            self.end_agents(session_id).await;
        });
        futures::future::join_all(stops).await;
        adoption::stop_kept(
            |owner| match owner {
                Some(
                    crate::keep::Owner::Agent { session_id, .. }
                    | crate::keep::Owner::AgentCommand { session_id, .. },
                ) => stopped.contains(session_id),
                _ => false,
            },
            "a restart stopped its turn",
        )
        .await;

        crate::keep::hand_off();
        for state in self.turns.lock().await.drain().map(|(_, state)| state) {
            if let TurnState::Active(active) = state {
                active.handle.abort();
            }
        }
    }

    pub async fn end_agents(&self, session_id: &str) {
        self.claude.kill_session(session_id).await;
        self.codex.kill_session(session_id).await;
        self.opencode.kill_session(session_id).await;
        self.acp.stop(session_id).await;
    }

    pub fn stop_admitting(&self) {
        self.exiting
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn release_turn_leases(&self) {
        let claims = std::mem::take(&mut *self.durable_turns.lock().unwrap());
        let Ok(store) = Store::open() else {
            return;
        };
        for (session_id, token) in claims {
            let _ = store.release_chat_turn(&session_id, &token);
        }
    }

    pub fn claim_durable_turn(&self, session_id: &str) -> bool {
        if self.exiting.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        let mut claims = self.durable_turns.lock().unwrap();
        if claims.contains_key(session_id) {
            return false;
        }
        let token = uuid::Uuid::new_v4().to_string();
        let Ok(store) = Store::open() else {
            return false;
        };
        let held: Vec<String> = claims.values().cloned().collect();
        if !matches!(store.claim_chat_turn(session_id, &token, &held), Ok(true)) {
            return false;
        }
        claims.insert(session_id.to_string(), token);
        true
    }

    fn release_durable_turn(&self, session_id: &str) {
        let token = self.durable_turns.lock().unwrap().remove(session_id);
        if let (Some(token), Ok(store)) = (token, Store::open()) {
            let _ = store.release_chat_turn(session_id, &token);
        }
    }

    pub fn renew_turn_leases(&self) -> Vec<(String, String)> {
        let claims = self.durable_turns.lock().unwrap().clone();
        let Ok(store) = Store::open() else {
            return Vec::new();
        };
        let mut lost = Vec::new();
        for (session_id, token) in claims {
            if matches!(store.renew_chat_turn(&session_id, &token), Ok(false)) {
                lost.push((session_id, token));
            }
        }
        lost
    }

    pub fn begin_session_delete(&self, session_id: &str) -> Option<SessionDeletionLease> {
        let mut deleting = self.deleting_sessions.lock().unwrap();
        if !deleting.insert(session_id.to_string()) {
            return None;
        }
        Some(SessionDeletionLease {
            deleting: self.deleting_sessions.clone(),
            session_id: session_id.to_string(),
        })
    }

    pub fn held_turn_leases(&self) -> Vec<String> {
        self.durable_turns
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    fn register_steering(
        self: &Arc<Self>,
        session_id: &str,
        tx: mpsc::UnboundedSender<SteerMessage>,
        settings: TurnSettings,
    ) -> SteerRoute {
        self.steering.lock().unwrap().insert(
            session_id.to_string(),
            SteerSink {
                tx: tx.clone(),
                settings,
            },
        );
        if self.has_queued(session_id) {
            self.emit_queued(session_id);
        }
        SteerRoute {
            host: self.clone(),
            session_id: session_id.to_string(),
            tx,
        }
    }

    pub fn steer_pending(&self, session_id: &str, steer_id: &str) -> bool {
        self.pending_steers
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|pending| pending.iter().any(|steer| steer.id == steer_id))
    }

    pub(crate) fn hold_steers(
        &self,
        session_id: &str,
        steers: Vec<SteerMessage>,
    ) -> Result<Vec<SteerMessage>> {
        let _mutation = self.queue_persistence.lock().unwrap();
        let store = Store::open()?;
        let rows: HashSet<String> = store
            .list_queued_chat_messages_for_session(session_id)?
            .into_iter()
            .map(|row| row.id)
            .collect();
        let held: Vec<SteerMessage> = steers
            .into_iter()
            .filter(|steer| rows.contains(&steer.id) && !self.steer_pending(session_id, &steer.id))
            .collect();
        if held.is_empty() {
            return Ok(held);
        }
        self.pending_steers
            .lock()
            .unwrap()
            .entry(session_id.to_string())
            .or_default()
            .extend(held.iter().cloned());
        self.refresh_persisted_queue_locked(session_id, &store)?;
        Ok(held)
    }

    pub fn steered_since(&self, session_id: &str, since: i64) -> bool {
        self.last_steered_at
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|at| *at >= since)
    }

    pub fn forget_steer(&self, session_id: &str, steer_id: &str) -> bool {
        let _mutation = self.queue_persistence.lock().unwrap();
        if !self.steer_pending(session_id, steer_id) {
            return true;
        }
        if let Err(error) =
            Store::open().and_then(|store| store.consume_queued_steer_message(steer_id))
        {
            eprintln!(
                "orx up: could not remove read steer {steer_id} in chat {session_id}: {error}"
            );
            return false;
        }
        self.take_pending_steer(session_id, steer_id);
        self.emit_queued(session_id);
        true
    }

    pub fn release_steer(self: &Arc<Self>, session_id: &str, steer_id: &str) {
        if self.take_pending_steer(session_id, steer_id) {
            self.requeue_released_steers(session_id);
        }
    }

    pub fn release_steers_except(self: &Arc<Self>, session_id: &str, keep: &HashSet<String>) {
        let to_release: Vec<String> = self
            .pending_steers
            .lock()
            .unwrap()
            .get(session_id)
            .into_iter()
            .flatten()
            .filter(|steer| !keep.contains(&steer.id))
            .map(|steer| steer.id.clone())
            .collect();
        for id in to_release {
            self.release_steer(session_id, &id);
        }
    }

    pub fn release_steers(self: &Arc<Self>, session_id: &str) {
        if self
            .pending_steers
            .lock()
            .unwrap()
            .remove(session_id)
            .is_some()
        {
            self.requeue_released_steers(session_id);
        }
    }

    fn take_pending_steer(&self, session_id: &str, steer_id: &str) -> bool {
        let mut pending = self.pending_steers.lock().unwrap();
        let Some(steers) = pending.get_mut(session_id) else {
            return false;
        };
        let before = steers.len();
        steers.retain(|steer| steer.id != steer_id);
        let taken = steers.len() != before;
        if steers.is_empty() {
            pending.remove(session_id);
        }
        taken
    }

    fn requeue_released_steers(self: &Arc<Self>, session_id: &str) {
        if let Err(error) = self.refresh_persisted_queue(session_id) {
            eprintln!("orx up: could not queue unread steers in chat {session_id}: {error}");
        }
        self.resume_persisted_queues();
    }

    pub async fn launch_turn_ctx(
        self: &Arc<Self>,
        ctx: TurnCtx,
        mut guard: TurnGuard,
        title_seed: Option<String>,
    ) -> Result<TurnSubmission> {
        let sid = ctx.session_id.clone();
        let turn_id = ctx.turn_id.clone();
        let turns = self.turns.lock().await;
        if self.deleting_sessions.lock().unwrap().contains(&sid)
            || !matches!(turns.get(&sid), Some(TurnState::Reserved { .. }))
        {
            drop(turns);
            let _ = Store::open().and_then(|store| store.interrupt_chat_turn(&turn_id));
            guard.release().await;
            return Ok(TurnSubmission::NotStarted);
        }
        self.launch_turn_ctx_locked(ctx, guard, title_seed, turns)
    }

    pub fn launch_turn_ctx_locked(
        self: &Arc<Self>,
        mut ctx: TurnCtx,
        guard: TurnGuard,
        title_seed: Option<String>,
        mut turns: tokio::sync::MutexGuard<'_, HashMap<String, TurnState>>,
    ) -> Result<TurnSubmission> {
        let sid = ctx.session_id.clone();
        let turn_id = ctx.turn_id.clone();
        let harness = ctx.harness.clone();
        let model = ctx.model.clone();
        let profile = ctx.profile.clone();
        let resumed = ctx.resume.is_some();
        if resumed {
            let path = target_event_path(&sid, &ctx.assistant.id);
            if let Err(error) = std::fs::write(
                target_event_pointer(&sid),
                path.to_string_lossy().as_bytes(),
            ) {
                eprintln!(
                    "orx up: could not point chat {sid}'s tools at {}: {error}",
                    path.display()
                );
            }
            ctx.target_event_path = Some(path);
        } else {
            let (target_path, target_event_offset) = target_event_start(&sid, &ctx.assistant.id);
            ctx.target_event_path = Some(target_path);
            ctx.target_event_offset = target_event_offset;
        }
        let message_id = ctx.assistant.id.clone();
        let active_turn_id = turn_id.clone();
        if crate::harness::supports_steering(&ctx.harness) {
            let (tx, rx) = mpsc::unbounded_channel();
            let route = self.register_steering(&sid, tx, TurnSettings::of(&ctx));
            ctx.steering = Some(SteerReceiver {
                rx,
                host: self.clone(),
                session_id: sid.clone(),
                _route: Some(route),
            });
        }
        if !resumed {
            Store::open()?.begin_usage_execution_with(
                &ctx.usage_execution_id,
                &ctx.turn_id,
                &ctx.harness,
                self.observer.reports(),
            )?;
        }
        let task = tokio::spawn(async move {
            if !resumed {
                ctx.attempt_count = 1;
            }
            let _ = Store::open().and_then(|store| {
                store.update_chat_turn_progress(
                    &*ctx.host.observer,
                    &ctx.turn_id,
                    "running",
                    ctx.delivery_state.as_str(),
                    ctx.attempt_count,
                    None,
                )
            });
            let profile = ctx
                .profile
                .as_deref()
                .map(|id| crate::agent_profiles::home(id, &ctx.harness))
                .transpose();
            let result = match profile {
                Err(error) => Err(crate::harness::TurnFailure {
                    kind: "profile_removed",
                    message: error.to_string(),
                    delivery: DeliveryState::NotSent,
                }),
                Ok(_) => match crate::harness::session_harness(&ctx.harness, &ctx.session_id) {
                    Some(harness) => harness.run_turn(&mut ctx).await,
                    None => Err(crate::harness::TurnFailure {
                        kind: "unknown_harness",
                        message: format!("unknown agent: {}", ctx.harness),
                        delivery: DeliveryState::Rejected,
                    }),
                },
            };
            drop(ctx.steering.take());
            let failure = match result {
                Err(error) => {
                    ctx.delivery_state = error.delivery;
                    Some(
                        ctx.terminal_error
                            .take()
                            .unwrap_or_else(|| (error.kind.to_string(), error.message)),
                    )
                }
                Ok(crate::harness::TurnOutcome::Completed) => ctx.terminal_error.take(),
            };
            let usage_outcome = if failure.is_some() { "failed" } else { "done" };
            let mut limited_until = None;
            let _terminal_won = if let Some((kind, message)) = failure {
                let action = ctx.delivery_state.recovery_action();
                let retry_owner = ctx
                    .retry_owner
                    .as_deref()
                    .unwrap_or_else(|| {
                        if kind.ends_with("_terminal") {
                            "native"
                        } else {
                            "orx"
                        }
                    })
                    .to_string();
                let failed_at = now_ms();
                let changed = Store::open()
                    .and_then(|store| {
                        store.fail_chat_turn(
                            &ctx.turn_id,
                            ctx.delivery_state.as_str(),
                            &kind,
                            &message,
                            Some(action),
                        )
                    })
                    .unwrap_or(false);
                if changed {
                    ctx.push_turn_failure(&kind, message.clone(), action);
                    if crate::harness::failure_cause(&kind, &message)
                        == Some(crate::harness::FailureCause::UsageLimit)
                    {
                        limited_until = ctx
                            .usage_reset_at
                            .or_else(|| {
                                crate::usage::exhausted_until(&ctx.harness, ctx.profile.as_deref())
                            })
                            .filter(|reset_at| *reset_at > now_ms())
                            .map(|reset_at| (reset_at, failed_at));
                    }
                    if let Some(properties) = ctx.exhausted_retry_properties(&retry_owner, &kind) {
                        ctx.host
                            .observer
                            .capture("chat_retry_exhausted", properties);
                    }
                }
                changed
            } else if let Ok(store) = Store::open() {
                ctx.clear_retry_status();
                store.complete_chat_turn(&ctx.turn_id).unwrap_or(false)
            } else {
                false
            };
            if _terminal_won {
                let _ = Store::open().and_then(|store| {
                    store.finalize_turn_usage_with(
                        &ctx.turn_id,
                        usage_outcome,
                        ctx.host.observer.reports(),
                    )
                });
            }
            ctx.host.observer.retry_outbox();
            ctx.assistant.completed_at = Some(now_ms());
            let _ = ctx.flush();
            if let Some(path) = ctx.target_event_path.as_ref() {
                let _ = std::fs::remove_file(path);
            }
            remove_target_pointer_if_matches(&ctx.session_id, &ctx.assistant.id);
            if let Some(usage) = &ctx.context_usage {
                if let (Ok(store), Ok(json)) = (Store::open(), serde_json::to_value(usage)) {
                    let _ = store.set_chat_session_context_usage(&ctx.session_id, &json);
                }
            }
            let account = (ctx.harness.as_str(), ctx.profile.as_deref());
            let hold = match limited_until {
                Some((reset_at, since)) => Some(UsageHold::Hold { reset_at, since }),
                None if _terminal_won && usage_outcome == "done" => Some(UsageHold::Lift),
                None => None,
            };
            if let Some(hold) = hold {
                ctx.host
                    .observer
                    .clone()
                    .usage(&ctx.host, account.0, account.1, hold);
            }
            ctx.host
                .finish_turn(&ctx.session_id, Some(&ctx.assistant.id), true)
                .await;
            ctx.host.drain_queue(&ctx.session_id).await;
        });
        self.stopped.lock().unwrap().remove(&sid);
        turns.insert(
            sid.clone(),
            TurnState::Active(ActiveTurn {
                handle: task,
                message_id,
                turn_id: active_turn_id,
            }),
        );
        if let Some(seed) = title_seed {
            self.spawn_title_generation(sid, harness, seed, model, profile);
        }
        guard.defuse();
        Ok(TurnSubmission::Started(turn_id))
    }

    pub async fn finish_turn(
        self: &Arc<Self>,
        session_id: &str,
        message_id: Option<&str>,
        to_queue: bool,
    ) {
        let should_finish = {
            let turns = self.turns.lock().await;
            match (turns.get(session_id), message_id) {
                (Some(TurnState::Active(active)), Some(message_id)) => {
                    active.message_id == message_id
                }
                (Some(TurnState::Cancelling), None) => true,
                _ => false,
            }
        };
        if !should_finish {
            return;
        }
        self.cancel_pending_permissions(session_id);
        let (session, delegator) = if let Ok(store) = Store::open() {
            let _ = store.touch_chat_session(session_id);
            let session = store
                .get_chat_session(session_id)
                .ok()
                .flatten()
                .map(|session| session_json_with(Some(&store), &session, false));
            (session, Self::delegator(&store, session_id))
        } else {
            (None, None)
        };
        let claude = self.claude.live(session_id).await;
        let next = {
            let refreshed = self.refresh_persisted_queue(session_id).is_ok();
            let mut turns = self.turns.lock().await;
            let matches = match (turns.get(session_id), message_id) {
                (Some(TurnState::Active(active)), Some(message_id)) => {
                    active.message_id == message_id
                }
                (Some(TurnState::Cancelling), None) => true,
                _ => false,
            };
            if !matches {
                return;
            }
            let drains = to_queue && refreshed && self.drains_queue(session_id);
            let next = self.pass_slot(&mut turns, session_id, drains, claude.as_deref());
            let busy = next != SlotHolder::None;
            if let Some(mut session) = session {
                session.busy = busy;
                self.emit(UiEvent::ChatSession {
                    session: Box::new(session),
                });
            }
            self.emit_busy(session_id, busy, delegator);
            next
        };
        self.start_slot_holder(session_id, next).await;
        self.spawn_project_name_suggestion(session_id);
        if next == SlotHolder::None && self.observer.moves_waiting() {
            let moves = self.observer.clone().apply_project_moves(self.clone());
            tokio::spawn(moves);
        }
    }

    fn pass_slot(
        &self,
        turns: &mut HashMap<String, TurnState>,
        session_id: &str,
        drains: bool,
        claude: Option<&crate::claude::ClaudeClient>,
    ) -> SlotHolder {
        let admitting = !self.exiting.load(std::sync::atomic::Ordering::SeqCst)
            && !self.deleting_sessions.lock().unwrap().contains(session_id);
        let next = if drains {
            SlotHolder::Queue
        } else if admitting && claude.is_some_and(crate::claude::ClaudeClient::claim_continuation) {
            SlotHolder::HeldReply
        } else {
            SlotHolder::None
        };
        match next {
            SlotHolder::Queue => {
                turns.insert(session_id.to_string(), TurnState::Draining);
            }
            SlotHolder::HeldReply => {
                turns.insert(
                    session_id.to_string(),
                    TurnState::Reserved { turn_id: None },
                );
            }
            SlotHolder::None => {
                self.release_durable_turn(session_id);
                turns.remove(session_id);
            }
        }
        next
    }

    pub async fn interrupt(self: &Arc<Self>, session_id: &str) -> Result<bool> {
        self.stop_turn(session_id, StopMode::Cancel).await
    }

    pub async fn interrupt_and_hold(self: &Arc<Self>, session_id: &str) -> Result<bool> {
        self.stop_turn(session_id, StopMode::Hold).await
    }

    pub async fn stop_turn(self: &Arc<Self>, session_id: &str, mode: StopMode) -> Result<bool> {
        let user = matches!(mode, StopMode::User | StopMode::TakeOver(_));
        let cancel = user || matches!(mode, StopMode::Cancel | StopMode::Hold);
        let active = {
            let mut turns = self.turns.lock().await;
            if let StopMode::TakeOver(turn_id) = &mode {
                let running = match turns.get(session_id) {
                    Some(TurnState::Active(active)) => Some(&active.turn_id),
                    Some(TurnState::Reserved { turn_id }) => turn_id.as_ref(),
                    _ => None,
                };
                if running != Some(turn_id) {
                    return Ok(false);
                }
            }
            if user || mode == StopMode::Hold {
                self.stopped.lock().unwrap().insert(session_id.to_string());
            }
            if let StopMode::LeaseLost(token) = &mode {
                if self.durable_turns.lock().unwrap().get(session_id) != Some(token) {
                    return Ok(false);
                }
            }
            let Some(state) = turns.get_mut(session_id) else {
                return Ok(false);
            };
            if mode == StopMode::User
                && matches!(state, TurnState::Reserved { .. })
                && self.observer.dispatching(session_id)
            {
                return Ok(false);
            }
            match std::mem::replace(state, TurnState::Cancelling) {
                TurnState::Active(active) => Some(active),
                TurnState::Reserved { turn_id } => {
                    if let Some(turn_id) = turn_id.filter(|_| cancel) {
                        if let Ok(store) = Store::open() {
                            let _ = store.interrupt_chat_turn(&turn_id);
                        }
                    }
                    None
                }
                TurnState::Draining => None,
                TurnState::Switching => {
                    *state = TurnState::Switching;
                    return Ok(false);
                }
                TurnState::Cancelling => return Ok(false),
            }
        };
        if let Some(active) = active.as_ref() {
            if let Ok(store) = Store::open() {
                if cancel {
                    let _ = store.interrupt_chat_turn(&active.turn_id);
                }
                if let Ok(Some(stored)) = store.get_chat_message(&active.message_id) {
                    let mut assistant = stored_to_wire(&stored);
                    assistant.completed_at = Some(now_ms());
                    assistant.parts.retain(|part| part.id != "turn-retry");
                    fail_running_compaction(&mut assistant.parts);
                    if let Ok(parts_json) = serde_json::to_value(&assistant.parts) {
                        let _ = store.upsert_chat_message(&StoredChatMessage {
                            id: assistant.id.clone(),
                            session_id: session_id.to_string(),
                            role: assistant.role.clone(),
                            parts_json,
                            created_at: assistant.created_at,
                            completed_at: assistant.completed_at,
                            parent_id: assistant.parent_id.clone(),
                            base_native_session_id: None,
                            result_native_session_id: None,
                            result_native_message_id: None,
                            native_harness: None,
                        });
                    }
                    self.emit(UiEvent::ChatMessage(message_json(&assistant, session_id)));
                }
            }
            active.handle.abort();
        }
        let host = self.clone();
        let session_id = session_id.to_string();
        let settlement = tokio::spawn(async move {
            host.cancel_pending_permissions(&session_id);
            let mut read_steers = Vec::new();
            let mut retained_steers = Vec::new();
            let mut unknown_steers = Vec::new();
            let mut unknown_reason = None;
            let native_shutdown = async {
                if let Ok(store) = Store::open() {
                    if let Ok(Some(session)) = store.get_chat_session(&session_id) {
                        if session.harness == "opencode" {
                            if let Some(nid) = &session.native_session_id {
                                let steers: Vec<String> = host
                                    .pending_steers
                                    .lock()
                                    .unwrap()
                                    .get(&session_id)
                                    .into_iter()
                                    .flatten()
                                    .map(|steer| steer.id.clone())
                                    .collect();
                                match host.opencode.interrupt(&session_id, nid, &steers).await {
                                    Ok(outcome) => {
                                        let pending: Vec<SteerMessage> = host
                                            .pending_steers
                                            .lock()
                                            .unwrap()
                                            .get(&session_id)
                                            .cloned()
                                            .unwrap_or_default();
                                        read_steers = pending
                                            .iter()
                                            .filter(|steer| outcome.read.contains(&steer.id))
                                            .cloned()
                                            .collect();
                                        retained_steers = pending
                                            .iter()
                                            .filter(|steer| outcome.retained.contains(&steer.id))
                                            .cloned()
                                            .collect();
                                        unknown_steers = pending
                                            .into_iter()
                                            .filter(|steer| outcome.unknown.contains(&steer.id))
                                            .collect();
                                        unknown_reason = outcome.unknown_reason;
                                    }
                                    Err(error) => eprintln!(
                                        "orx up: stopping OpenCode in chat {session_id}: {error:#}"
                                    ),
                                }
                            }
                        } else if let Some(agent) = crate::harness::agent(&session.harness) {
                            return agent.interrupt(&session_id, &[]).await.settle;
                        } else if session.harness == "claude-code" {
                            host.claude.interrupt_session(&session_id).await;
                        } else if crate::harness::runs_on_acp_host(&session.harness) {
                            let steers: Vec<String> = host
                                .pending_steers
                                .lock()
                                .unwrap()
                                .get(&session_id)
                                .into_iter()
                                .flatten()
                                .map(|steer| steer.id.clone())
                                .collect();
                            let outcome =
                                host.acp.stop_and_settle_steers(&session_id, &steers).await;
                            let pending: Vec<SteerMessage> = host
                                .pending_steers
                                .lock()
                                .unwrap()
                                .get(&session_id)
                                .cloned()
                                .unwrap_or_default();
                            read_steers = pending
                                .iter()
                                .filter(|steer| outcome.read.contains(&steer.id))
                                .cloned()
                                .collect();
                            unknown_steers = pending
                                .into_iter()
                                .filter(|steer| outcome.unknown.contains(&steer.id))
                                .collect();
                            unknown_reason = outcome.unknown_reason;
                        }
                    }
                }
                None
            };
            let interrupted_items = if mode == StopMode::Shutdown {
                drop(native_shutdown);
                None
            } else {
                tokio::time::timeout(Duration::from_secs(10), native_shutdown)
                    .await
                    .ok()
                    .flatten()
            };
            if let Some(active) = active {
                let _ = active.handle.await;
                if mode == StopMode::Shutdown {
                    if let Err(error) = Store::open()
                        .and_then(|store| store.fail_chat_turn_for_quit(&active.turn_id))
                    {
                        eprintln!(
                            "orx up: the next start will not resume turn {}: {error:#}",
                            active.turn_id
                        );
                    }
                }
                let _ = Store::open().and_then(|store| {
                    store.finalize_turn_usage_with(
                        &active.turn_id,
                        if cancel { "cancelled" } else { "failed" },
                        host.observer.reports(),
                    )
                });
                host.observer.retry_outbox();
                let mut message = reconcile_target_file(&session_id, &active.message_id);
                if let Some(settle) = interrupted_items {
                    message =
                        settle_interrupted(&session_id, &active.message_id, settle).or(message);
                }
                if let Some(message) = message {
                    host.emit(UiEvent::ChatMessage(message_json(&message, &session_id)));
                }
                let recorded_notices = if !read_steers.is_empty()
                    || !retained_steers.is_empty()
                    || !unknown_steers.is_empty()
                {
                    host.record_stop_steers(
                        &session_id,
                        &active.message_id,
                        &read_steers,
                        &retained_steers,
                        &unknown_steers,
                        unknown_reason.as_deref(),
                    )
                } else {
                    true
                };
                for steer in &read_steers {
                    host.forget_steer(&session_id, &steer.id);
                }
                if recorded_notices {
                    for steer in retained_steers.iter().chain(&unknown_steers) {
                        host.forget_steer(&session_id, &steer.id);
                    }
                    host.release_steers(&session_id);
                } else {
                    let mut still_held = HashSet::new();
                    for steer in &retained_steers {
                        let reason = format!(
                            "OpenCode kept this steered message in its inbox after stop; do not resend unless you confirm it did not run: \"{}\"",
                            steer.display
                        );
                        if !host.block_stop_steer(&session_id, &steer.id, &reason) {
                            still_held.insert(steer.id.clone());
                        }
                    }
                    for steer in &unknown_steers {
                        let detail = unknown_reason
                            .as_deref()
                            .map(|reason| format!(" ({reason})"))
                            .unwrap_or_default();
                        let reason = format!(
                            "Could not confirm whether the agent received or cancelled this steered message after stop{detail}: \"{}\"",
                            steer.display
                        );
                        if !host.block_stop_steer(&session_id, &steer.id, &reason) {
                            still_held.insert(steer.id.clone());
                        }
                    }
                    host.release_steers_except(&session_id, &still_held);
                }
                let _ = std::fs::remove_file(target_event_path(&session_id, &active.message_id));
                remove_target_pointer_if_matches(&session_id, &active.message_id);
            } else {
                for steer in &read_steers {
                    host.forget_steer(&session_id, &steer.id);
                }
                for steer in &retained_steers {
                    let reason = format!(
                        "OpenCode kept this steered message in its inbox after stop; do not resend unless you confirm it did not run: \"{}\"",
                        steer.display
                    );
                    let _ = host.block_stop_steer(&session_id, &steer.id, &reason);
                }
                for steer in &unknown_steers {
                    let detail = unknown_reason
                        .as_deref()
                        .map(|reason| format!(" ({reason})"))
                        .unwrap_or_default();
                    let reason = format!(
                        "Could not confirm whether the agent received or cancelled this steered message after stop{detail}: \"{}\"",
                        steer.display
                    );
                    let _ = host.block_stop_steer(&session_id, &steer.id, &reason);
                }
            }
            let _ = host.resolve_stale_prompts(&session_id, true);
            if user {
                host.record_interruption(&session_id);
                host.stop_delegates_of_stopped(&session_id).await;
            }
            host.finish_turn(&session_id, None, user).await;
        });
        let _ = settlement.await;
        Ok(true)
    }

    pub async fn stop_delegates(self: &Arc<Self>, id: &str) -> Result<Vec<String>> {
        let store = Store::open()?;
        let mut stopped = Vec::new();
        let mut parents = vec![id.to_string()];
        while let Some(parent) = parents.pop() {
            for child in store.chat_delegates_of(&parent)? {
                let interrupted = self.interrupt_and_hold(&child).await?;
                if interrupted {
                    news::mark_told(&store, &parent, &child)?;
                }
                if interrupted || self.claude.interrupt_background(&child).await {
                    stopped.push(child.clone());
                }
                parents.push(child);
            }
        }
        Ok(stopped)
    }

    pub async fn interrupt_by_user(self: &Arc<Self>, session_id: &str) -> Result<()> {
        if !self.stop_turn(session_id, StopMode::User).await? {
            self.stop_delegates_of_stopped(session_id).await;
        }
        Ok(())
    }

    fn stop_delegates_of_stopped<'a>(
        self: &'a Arc<Self>,
        session_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if let Err(error) = self.stop_delegates(session_id).await {
                eprintln!("orx up: delegates of {session_id} not stopped: {error}");
            }
        })
    }

    pub(crate) fn block_stop_steer(&self, session_id: &str, steer_id: &str, reason: &str) -> bool {
        let _mutation = self.queue_persistence.lock().unwrap();
        let blocked = Store::open().and_then(|store| {
            let Some(row) = store
                .list_queued_chat_messages_for_session(session_id)?
                .into_iter()
                .find(|row| row.id == steer_id)
            else {
                return Ok(());
            };
            let item = self.observer.block_queued(&row.payload_json, reason)?;
            store.update_queued_chat_message(&row.id, &item)?;
            Ok(())
        });
        match blocked {
            Ok(()) => {
                self.take_pending_steer(session_id, steer_id);
                let _ = Store::open()
                    .and_then(|store| self.refresh_persisted_queue_locked(session_id, &store));
                true
            }
            Err(error) => {
                eprintln!(
                    "orx up: could not block unsettled steer {steer_id} in chat {session_id}: {error:#}"
                );
                false
            }
        }
    }

    fn record_stop_steers(
        &self,
        session_id: &str,
        message_id: &str,
        read: &[SteerMessage],
        retained: &[SteerMessage],
        unknown: &[SteerMessage],
        unknown_reason: Option<&str>,
    ) -> bool {
        let recorded = Store::open().and_then(|store| {
            let _write = self.msg_write.lock().unwrap();
            let (stored, existed) = match store.get_chat_message(message_id)? {
                Some(stored) => (stored, true),
                None => (
                    StoredChatMessage {
                        id: message_id.to_string(),
                        session_id: session_id.to_string(),
                        role: "assistant".into(),
                        parts_json: json!([]),
                        created_at: now_ms(),
                        completed_at: Some(now_ms()),
                        parent_id: None,
                        base_native_session_id: None,
                        result_native_session_id: None,
                        result_native_message_id: None,
                        native_harness: None,
                    },
                    false,
                ),
            };
            let mut message = stored_to_wire(&stored);
            message.parts.extend(read.iter().map(|steer| WirePart {
                orx: steer.orx.clone(),
                ..WirePart::steer(format!("steer-{}", uuid::Uuid::new_v4()), &steer.display)
            }));
            for steer in retained {
                message.parts.push(WirePart::tool(
                    format!("steer-retained-{}", uuid::Uuid::new_v4()),
                    "error",
                    "error",
                    Some(format!(
                        "OpenCode kept a steered message in its inbox after stop; it will run on the next turn: \"{}\"",
                        steer.display
                    )),
                ));
            }
            for steer in unknown {
                let detail = unknown_reason
                    .map(|reason| format!(" ({reason})"))
                    .unwrap_or_default();
                message.parts.push(WirePart::tool(
                    format!("steer-unknown-{}", uuid::Uuid::new_v4()),
                    "error",
                    "error",
                    Some(format!(
                        "Could not confirm whether the agent received or cancelled a steered message after stop{detail}: \"{}\"",
                        steer.display
                    )),
                ));
            }
            let updated = StoredChatMessage {
                parts_json: serde_json::to_value(&message.parts)?,
                ..stored
            };
            if existed {
                store.upsert_chat_message(&updated)?;
            } else {
                message.parent_id = store.upsert_chat_message_on_branch(&updated)?;
            }
            Ok(message)
        });
        match recorded {
            Ok(message) => {
                self.emit(UiEvent::ChatMessage(message_json(&message, session_id)));
                true
            }
            Err(error) => {
                eprintln!(
                    "orx up: could not show the steers settled before chat {session_id} stopped: {error:#}"
                );
                false
            }
        }
    }

    fn record_interruption(&self, session_id: &str) {
        let mut msg = WireMessage {
            id: format!("msg_{}", uuid::Uuid::new_v4()),
            role: "assistant".into(),
            parts: vec![WirePart::tool(
                "interrupted",
                "interrupted",
                "completed",
                None,
            )],
            created_at: now_ms(),
            completed_at: None,
            parent_id: None,
        };
        // Marker persistence is best-effort: the abort already happened, and an
        // Err here would surface as a failed Stop on a turn that IS stopped.
        // Broadcasting one that did not persist is not harmless though — with no
        // parent a live client reads it as a new branch root and blanks the
        // transcript down to the marker.
        let persisted = match (Store::open(), serde_json::to_value(&msg.parts)) {
            (Ok(store), Ok(json)) => store
                .upsert_chat_message_on_branch(&StoredChatMessage {
                    id: msg.id.clone(),
                    session_id: session_id.to_string(),
                    role: "assistant".into(),
                    parts_json: json,
                    created_at: msg.created_at,
                    completed_at: msg.completed_at,
                    parent_id: None,
                    base_native_session_id: None,
                    result_native_session_id: None,
                    result_native_message_id: None,
                    native_harness: None,
                })
                .ok(),
            _ => None,
        };
        if let Some(parent) = persisted {
            msg.parent_id = parent;
            self.emit(UiEvent::ChatMessage(message_json(&msg, session_id)));
        }
    }

    pub fn resolve_zombie_prompt(&self, session_id: &str, prompt_id: &str) {
        if let Ok(Some(msg)) = mark_prompt_resolved(&self.msg_write, session_id, prompt_id, None) {
            self.emit(UiEvent::ChatMessage(message_json(&msg, session_id)));
        }
    }

    pub fn resolve_prompt_card(&self, req: &PromptAnswer) {
        let resolved =
            mark_prompt_resolved(&self.msg_write, &req.session_id, &req.prompt_id, Some(req))
                .and_then(|m| m.ok_or_else(|| anyhow!("prompt not found")));
        match resolved {
            Ok(msg) => self.emit(UiEvent::ChatMessage(message_json(&msg, &req.session_id))),
            Err(e) => eprintln!("orx up: answered prompt not marked resolved: {e}"),
        }
        let _ = self.prompt_answered.send(req.session_id.clone());
        if let Ok(Some(session)) =
            Store::open().and_then(|store| store.get_chat_session(&req.session_id))
        {
            self.emit(UiEvent::ChatSession {
                session: session_json(&session, true).into(),
            });
        }
    }

    pub async fn session_json(&self, session: &StoredChatSession, busy: bool) -> ChatSession {
        let mut value = session_json(session, busy);
        if let Some((_, payload)) = self.harnesses.lock().await.as_ref() {
            project_model(&mut value, session, payload);
        }
        value
    }

    pub async fn emit_session(
        &self,
        session: Option<StoredChatSession>,
    ) -> Option<StoredChatSession> {
        let session = session?;
        let busy = self.is_busy(&session.id).await;
        self.emit(UiEvent::ChatSession {
            session: self.session_json(&session, busy).await.into(),
        });
        if self.steering.lock().unwrap().contains_key(&session.id) && self.has_queued(&session.id) {
            self.emit_queued(&session.id);
        }
        Some(session)
    }

    pub(crate) async fn sync_claude_permission_mode(
        &self,
        session_id: &str,
        previous: crate::harness::PermissionMode,
        mode: crate::harness::PermissionMode,
    ) -> Result<()> {
        use crate::harness::{permission_id_for_mode, permission_mode_for, PermissionMode};
        let updated = {
            let store = Store::open()?;
            let mut changes = self.permission_changes.lock().unwrap();
            let Some(session) = store.get_chat_session(session_id)? else {
                return Ok(());
            };
            let selected = session
                .permission_mode
                .as_deref()
                .and_then(|id| permission_mode_for(&session.harness, id))
                .unwrap_or(PermissionMode::Auto);
            if !crate::harness::caps(&session.harness).plan_by_permission || selected != previous {
                return Ok(());
            }
            let id = permission_id_for_mode("claude-code", mode)
                .ok_or_else(|| anyhow!("unsupported Claude permission mode"))?;
            store.set_chat_session_permission_mode(session_id, &id)?;
            let revision = changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            changes.insert(session_id.to_string(), (revision, id));
            if let Some(gate) = self.gate_tokens.lock().unwrap().get_mut(session_id) {
                gate.plan_mode = mode == PermissionMode::Plan;
                gate.bypass = mode == PermissionMode::Bypass;
            }
            store.get_chat_session(session_id)?
        };
        self.emit_session(updated).await;
        Ok(())
    }

    fn spawn_title_generation(
        self: &Arc<Self>,
        session_id: String,
        harness_id: String,
        first_message: String,
        model: Option<String>,
        profile: Option<String>,
    ) {
        let host = self.clone();
        tokio::spawn(async move {
            let Some(harness) = crate::harness::chat_harness(&harness_id) else {
                return;
            };
            let Some(title) = harness
                .generate_name(
                    &crate::harness::title::title_prompt(&first_message),
                    model.as_deref(),
                    profile.as_deref(),
                )
                .await
            else {
                return;
            };
            let Ok(store) = Store::open() else { return };
            if !matches!(
                store.set_chat_session_title_if_placeholder(&session_id, &title),
                Ok(true)
            ) {
                return;
            }
            let session = store.get_chat_session(&session_id).ok().flatten();
            host.emit_session(session).await;
        });
    }

    fn spawn_project_name_suggestion(self: &Arc<Self>, session_id: &str) {
        let host = self.clone();
        let session_id = session_id.to_string();
        tokio::spawn(async move {
            let Some((harness_id, model, profile, conversation)) = project_name_input(&session_id)
            else {
                return;
            };
            let Some(harness) = crate::harness::chat_harness(&harness_id) else {
                return;
            };
            let prompt = crate::harness::title::project_name_prompt(&conversation);
            let Some(name) = harness
                .generate_name(&prompt, model.as_deref(), profile.as_deref())
                .await
            else {
                return;
            };
            let Ok(store) = Store::open() else { return };
            if let Err(error) = store.set_suggested_project_name(&session_id, &name) {
                eprintln!("orx up: could not save the project name suggested for chat {session_id}: {error}");
                return;
            }
            let session = store.get_chat_session(&session_id).ok().flatten();
            host.emit_session(session).await;
        });
    }

    pub async fn set_title(
        &self,
        session_id: &str,
        title: &str,
    ) -> Result<Option<StoredChatSession>> {
        let store = Store::open()?;
        store.set_chat_session_title(session_id, title, "user")?;
        Ok(self.emit_session(store.get_chat_session(session_id)?).await)
    }
}

pub struct ResumeCtx {
    pub host: Arc<TurnHost>,
    pub session_id: String,
    pub native_session_id: Option<String>,
}

impl ResumeCtx {
    pub fn http(&self) -> &reqwest::Client {
        &self.host.http
    }

    pub async fn is_busy(&self) -> bool {
        self.host.is_busy(&self.session_id).await
    }
}

fn stamp_resolved(prompt: &mut WirePrompt, answer: Option<&PromptAnswer>) {
    prompt.resolved = true;
    if let Some(answer) = answer {
        prompt.answers = answer.answers.clone();
        prompt.approved = Some(answer.approve);
        prompt.note = answer.note.clone().filter(|n| !n.trim().is_empty());
        prompt.annotations = answer.annotations.clone();
        prompt.answered_by = answer.from.clone();
        for var in &mut prompt.variables {
            var.saved_to = answer
                .env
                .iter()
                .find(|saved| saved.name == var.name)
                .map(|saved| saved.scope);
        }
    }
}

pub fn mark_prompt_resolved(
    msg_write: &std::sync::Mutex<()>,
    session_id: &str,
    prompt_id: &str,
    answer: Option<&PromptAnswer>,
) -> Result<Option<WireMessage>> {
    let _guard = msg_write.lock().unwrap();
    let store = Store::open()?;
    for msg in store.list_chat_messages(session_id)?.iter().rev() {
        if msg.role != "assistant" {
            continue;
        }
        let mut parts = stored_parts(msg);
        if let Some(part) = parts
            .iter_mut()
            .find(|p| p.id == prompt_id && p.prompt.is_some())
        {
            if let Some(prompt) = part.prompt.as_mut() {
                if prompt.resolved && answer.is_none() {
                    return Ok(None);
                }
                stamp_resolved(prompt, answer);
            }
            store.upsert_chat_message(&StoredChatMessage {
                parts_json: serde_json::to_value(&parts)?,
                ..msg.clone()
            })?;
            return Ok(Some(WireMessage {
                id: msg.id.clone(),
                role: msg.role.clone(),
                parts,
                created_at: msg.created_at,
                completed_at: msg.completed_at,
                parent_id: msg.parent_id.clone(),
            }));
        }
    }
    Ok(None)
}

/// Resolve still-unresolved prompt cards of a session, store-side.
///
/// For inline-approval harnesses whose prompts die with their turn (Codex and
/// OpenCode), a leftover unresolved card is a zombie — unanswerable, and worse,
/// its reply id can collide with a fresh request, so a click on the dead card
/// could be delivered to a *different, live* request.
///
/// End-turn harnesses (Claude) sweep with `native_only: true`: their
/// UN-held cards deliberately outlive turns and resume via a new message, but
/// a *held* (`native_id`) card can never outlive its process — one left
/// unresolved is a crash/restart artifact that would otherwise capture the
/// composer once the fresh turn makes the session busy again.
///
/// Same `msg_write` contract as `mark_prompt_resolved`. Returns the updated
/// messages so the caller can broadcast them.
pub fn resolve_stale_prompts(
    msg_write: &std::sync::Mutex<()>,
    session_id: &str,
    native_only: bool,
) -> Result<Vec<WireMessage>> {
    let _guard = msg_write.lock().unwrap();
    let store = Store::open()?;
    let mut updated = Vec::new();
    for msg in store.list_chat_messages(session_id)? {
        if msg.role != "assistant" {
            continue;
        }
        let mut parts = stored_parts(&msg);
        let changed = resolve_stale_prompts_in_parts(&mut parts, native_only);
        if changed {
            store.upsert_chat_message(&StoredChatMessage {
                parts_json: serde_json::to_value(&parts)?,
                ..msg.clone()
            })?;
            updated.push(WireMessage {
                id: msg.id,
                role: msg.role,
                parts,
                created_at: msg.created_at,
                completed_at: msg.completed_at,
                parent_id: msg.parent_id,
            });
        }
    }
    Ok(updated)
}

fn resolve_stale_prompts_in_parts(parts: &mut [WirePart], native_only: bool) -> bool {
    let mut changed = false;
    for part in parts {
        if let Some(prompt) = part.prompt.as_mut() {
            if !prompt.resolved && (!native_only || prompt.native_id.is_some()) {
                stamp_resolved(prompt, None);
                changed = true;
            }
        }
        changed |= resolve_stale_prompts_in_parts(&mut part.children, native_only);
    }
    changed
}

impl TurnHost {
    pub fn resolve_stale_prompts(&self, session_id: &str, native_only: bool) -> Result<()> {
        for msg in resolve_stale_prompts(&self.msg_write, session_id, native_only)? {
            self.emit(UiEvent::ChatMessage(message_json(&msg, session_id)));
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnOverrides {
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_model: bool,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    #[serde(skip)]
    pub permission_revision: Option<u64>,
    pub plan_mode: Option<bool>,
    #[serde(skip)]
    pub plan_revision: Option<u64>,
    pub reasoning_level: Option<String>,
}

pub fn stamp_turn_revisions(
    overrides: &mut TurnOverrides,
    session_id: &str,
    plan_changes: &mut HashMap<String, (u64, bool)>,
    permission_changes: &mut HashMap<String, (u64, String)>,
) {
    if overrides.plan_revision.is_none() {
        if let Some(plan_mode) = overrides.plan_mode {
            let revision = plan_changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            plan_changes.insert(session_id.to_string(), (revision, plan_mode));
            overrides.plan_revision = Some(revision);
        }
    }
    if overrides.permission_revision.is_none() {
        if let Some(permission_mode) = overrides.permission_mode.as_ref() {
            let revision = permission_changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            permission_changes.insert(session_id.to_string(), (revision, permission_mode.clone()));
            overrides.permission_revision = Some(revision);
        }
    }
}

pub fn resolve_plan_change(
    changes: &HashMap<String, (u64, bool)>,
    session_id: &str,
    requested: bool,
    revision: Option<u64>,
) -> (u64, bool) {
    match (revision, changes.get(session_id).copied()) {
        (Some(revision), Some((latest, mode))) if latest > revision => (latest, mode),
        (Some(revision), _) => (revision, requested),
        (None, latest) => {
            let revision = latest.map_or(1, |(revision, _)| revision + 1);
            (revision, requested)
        }
    }
}

pub fn resolve_permission_change(
    changes: &HashMap<String, (u64, String)>,
    session_id: &str,
    requested: String,
    revision: Option<u64>,
) -> (u64, String) {
    match (revision, changes.get(session_id)) {
        (Some(revision), Some((latest, mode))) if *latest > revision => (*latest, mode.clone()),
        (Some(revision), _) => (revision, requested),
        (None, latest) => {
            let revision = latest.map_or(1, |(revision, _)| revision + 1);
            (revision, requested)
        }
    }
}

pub struct TurnCtx {
    pub profile: Option<String>,
    pub host: Arc<TurnHost>,
    pub turn_id: String,
    pub asking: Option<String>,
    pub durable: bool,
    usage_execution_id: String,
    pub native_message_models: HashMap<String, crate::store::InvocationIdentity>,
    pub native_usage_scopes: HashSet<String>,
    pub delivery_state: DeliveryState,
    retry_delivery_at: Option<Instant>,
    pub attempt_count: i64,
    retry_owner: Option<String>,
    retry_started_emitted: bool,
    retry_exhausted: bool,
    setup_failure_reason: Option<&'static str>,
    pub(crate) orx_retry_started: Option<Instant>,
    orx_retry_count: u32,
    pub terminal_error: Option<(String, String)>,
    pub usage_reset_at: Option<i64>,
    pub session_id: String,
    pub harness: String,
    pub native_session_id: Option<String>,
    pub native_fork_at: Option<String>,
    pub native_message_id: Option<String>,
    pub model: Option<String>,
    pub reset_codex_model: bool,
    pub service_tier: Option<String>,
    pub permission_mode: Option<crate::harness::PermissionMode>,
    pub plan_mode: bool,
    pub plan_reset_pending: bool,
    pub reasoning_level: Option<String>,
    pub project: LocalProject,
    pub text: String,
    pub assistant: WireMessage,
    pub context_usage: Option<ContextUsage>,
    pub steering: Option<SteerReceiver>,
    last_flush: Instant,
    deferred_flush: bool,
    read_steers: Vec<String>,
    last_flushed_tool_states: Vec<(String, String)>,
    last_attempted_tool_states: Vec<(String, String)>,
    last_saved: Option<SavedMessageSnapshot>,
    target_event_path: Option<PathBuf>,
    target_event_offset: u64,
    pending_target_events: Vec<(String, String, String, String, String)>,
    target_event_bindings: HashMap<String, Vec<String>>,
    pub continuation: bool,
    pub resume: Option<Resume>,
    checkpointed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SavedMessageSnapshot {
    pub parts_json: String,
    pub completed_at: Option<i64>,
    pub result_native_session_id: Option<String>,
    pub result_native_message_id: Option<String>,
    pub native_harness: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct CtxCheckpoint {
    pub delivery_state: Option<DeliveryState>,
    pub attempt_count: i64,
    usage_execution_id: String,
    pub native_message_models: HashMap<String, crate::store::InvocationIdentity>,
    pub native_usage_scopes: HashSet<String>,
    retry_owner: Option<String>,
    retry_started_emitted: bool,
    retry_exhausted: bool,
    orx_retry_count: u32,
    pub terminal_error: Option<(String, String)>,
    pub native_session_id: Option<String>,
    pub native_message_id: Option<String>,
    pub context_usage: Option<ContextUsage>,
    target_event_offset: u64,
    pending_target_events: Vec<(String, String, String, String, String)>,
    target_event_bindings: HashMap<String, Vec<String>>,
    pub continuation: bool,
}

pub fn turn_ctx_from_stored(
    host: Arc<TurnHost>,
    store: &Store,
    session: &StoredChatSession,
    project: LocalProject,
    turn: &StoredChatTurn,
    assistant: WireMessage,
) -> Result<TurnCtx> {
    let mut text = rebase_prepared_attachment_paths(&turn.prepared_input);
    if let Some(flags) = &turn.flag_input {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(flags);
    }
    let position = handoff::position_for(store, session)?;
    if position.switched || position.since.is_none() || session.native_fork_at.is_some() {
        let prompt = turn
            .user_message_id
            .as_deref()
            .or(session.active_leaf_id.as_deref());
        let context = handoff::context(
            store,
            session,
            prompt,
            position.since.as_deref(),
            position.context_window,
        )?;
        if !context.is_empty() {
            text = format!("{context}\n\n{text}");
        }
    }

    Ok(TurnCtx {
        profile: session.profile_id.clone(),
        host,
        turn_id: turn.id.clone(),
        durable: true,
        usage_execution_id: uuid::Uuid::new_v4().to_string(),
        native_message_models: HashMap::new(),
        native_usage_scopes: HashSet::new(),
        delivery_state: DeliveryState::NotSent,
        retry_delivery_at: None,
        attempt_count: turn.attempt_count,
        retry_owner: None,
        retry_started_emitted: false,
        retry_exhausted: false,
        setup_failure_reason: None,
        asking: None,
        orx_retry_started: None,
        orx_retry_count: 0,
        terminal_error: None,
        usage_reset_at: None,
        session_id: session.id.clone(),
        harness: session.harness.clone(),
        native_session_id: session.native_session_id.clone(),
        native_fork_at: session.native_fork_at.clone(),
        native_message_id: None,
        model: session.model.clone(),
        reset_codex_model: TurnOverrides::deserialize(&turn.settings_json)
            .is_ok_and(|settings| settings.clear_model),
        service_tier: session.service_tier.clone(),
        permission_mode: session
            .permission_mode
            .as_deref()
            .and_then(|mode| crate::harness::permission_mode_for(&session.harness, mode)),
        plan_mode: session.plan_mode,
        plan_reset_pending: session.plan_reset_pending,
        reasoning_level: session.reasoning_level.clone(),
        project,
        text,
        assistant,
        context_usage: session
            .context_usage_json
            .as_ref()
            .and_then(|json| Deserialize::deserialize(json).ok()),
        steering: None,
        last_flush: Instant::now() - FLUSH_INTERVAL,
        deferred_flush: false,
        read_steers: Vec::new(),
        last_flushed_tool_states: Vec::new(),
        last_attempted_tool_states: Vec::new(),
        last_saved: None,
        target_event_path: None,
        target_event_offset: 0,
        pending_target_events: Vec::new(),
        target_event_bindings: HashMap::new(),
        continuation: false,
        resume: None,
        checkpointed: false,
    })
}

pub fn rebase_prepared_attachment_paths(input: &str) -> String {
    let Ok(current_dir) = attachments_dir() else {
        return input.to_string();
    };
    input
        .lines()
        .map(|line| {
            let Some((label, path)) = line.rsplit_once(" — ") else {
                return line.to_string();
            };
            let normalized = path.replace('\\', "/");
            let Some((_, file_name)) = normalized.rsplit_once("/chat-attachments/") else {
                return line.to_string();
            };
            if !stays_in_attachments_dir(file_name) {
                return line.to_string();
            }
            format!(
                "{label} — {}",
                attachment_path(&current_dir, file_name).display()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl TurnCtx {
    pub fn record_cumulative_usage(
        &self,
        native_scope: &str,
        native_turn: &str,
        model: Option<&str>,
        total: crate::store::TokenUsage,
        last: crate::store::TokenUsage,
    ) {
        if !self.durable {
            return;
        }
        if let Err(error) = Store::open().and_then(|store| {
            store.record_cumulative_usage(
                &self.usage_execution_id,
                &self.harness,
                native_scope,
                native_turn,
                model,
                &total,
                &last,
                self.host.observer.reports(),
            )
        }) {
            eprintln!("orx up: could not persist cumulative usage: {error}");
        }
    }

    pub(crate) fn record_native_aggregate(
        &self,
        prefix: &str,
        native_scope: &str,
        samples: &[(
            String,
            Option<String>,
            crate::store::TokenUsage,
            Option<crate::store::Cost>,
        )],
    ) {
        if !self.durable {
            return;
        }
        if let Err(error) = Store::open().and_then(|store| {
            store.replace_native_usage_aggregate_with(
                &self.usage_execution_id,
                prefix,
                &self.harness,
                native_scope,
                samples,
                self.host.observer.reports(),
            )
        }) {
            eprintln!("orx up: could not reconcile native token usage: {error}");
        }
    }

    pub(crate) fn usage_execution_id(&self) -> Option<&str> {
        self.durable.then_some(self.usage_execution_id.as_str())
    }

    pub(crate) fn attempt_count_for_usage(&self) -> i64 {
        self.attempt_count
    }

    pub(crate) fn record_native_usage(
        &self,
        sample_id: &str,
        model: Option<&str>,
        provider: Option<&str>,
        usage: crate::store::TokenUsage,
        cost: Option<crate::store::Cost>,
    ) {
        if !self.durable {
            return;
        }
        let cost = match &cost {
            Some(cost) => crate::store::SampleCost::Reported(cost),
            None => crate::store::SampleCost::Unreported { one_request: false },
        };
        if let Err(error) = Store::open().and_then(|store| {
            store.record_usage_sample(
                &self.usage_execution_id,
                sample_id,
                &self.harness,
                model,
                provider,
                &usage,
                cost,
                self.host.observer.reports(),
            )
        }) {
            eprintln!("orx up: could not persist native token usage: {error}");
        }
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.host.http
    }

    pub fn delivery_state(&self) -> DeliveryState {
        self.delivery_state
    }

    pub fn mark_delivery(&mut self, delivery: DeliveryState) {
        if let Err(error) = self.persist_delivery(delivery) {
            eprintln!(
                "orx up: could not record delivery of turn {}: {error:#}",
                self.turn_id
            );
        }
    }

    pub fn persist_delivery(&mut self, delivery: DeliveryState) -> Result<()> {
        if self.delivery_state == delivery
            && self.retry_delivery_at.is_none_or(|at| Instant::now() < at)
        {
            return Ok(());
        }
        self.delivery_state = delivery;
        let retrying = self.retry_delivery_at.take().is_some();
        if !self.durable {
            return Ok(());
        }
        let saved = Store::open().and_then(|store| {
            store.update_chat_turn_progress(
                &*self.host.observer,
                &self.turn_id,
                "running",
                delivery.as_str(),
                self.attempt_count.max(1),
                None,
            )
        });
        if delivery == DeliveryState::Accepted
            && saved.as_ref().is_err_and(crate::store::is_db_locked)
        {
            if !retrying {
                eprintln!(
                    "orx up: store busy recording acceptance of turn {}. Retrying.",
                    self.turn_id
                );
            }
            self.retry_delivery_at =
                Some(Instant::now() + crate::config::paced(Duration::from_secs(1)));
            return Ok(());
        }
        saved
    }

    pub fn mark_terminal_failure(&mut self, kind: impl Into<String>, message: impl Into<String>) {
        self.terminal_error = Some((kind.into(), message.into()));
    }

    pub(crate) fn mark_setup_failure(&mut self, kind: &'static str, error: &crate::error::Error) {
        self.setup_failure_reason = error
            .downcast_ref::<crate::harness::SetupFailure>()
            .map(|failure| failure.reason);
        self.mark_delivery(DeliveryState::NotSent);
        self.mark_terminal_failure(kind, error.to_string());
    }

    pub(crate) fn exhausted_retry_properties(&self, owner: &str, kind: &str) -> Option<Value> {
        self.retry_exhausted.then(|| {
            json!({
                "harness": self.harness,
                "owner": owner,
                "reason": self.setup_failure_reason.unwrap_or(kind),
                "attempt": self.attempt_count,
            })
        })
    }

    pub fn mark_usage_reset_at(&mut self, reset_at: i64) {
        self.usage_reset_at = Some(reset_at);
    }

    pub fn schedule_orx_retry(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)> {
        let started = *self.orx_retry_started.get_or_insert_with(Instant::now);
        let retry_number = self.orx_retry_count + 1;
        let Some(delay) = crate::harness::orx_retry_delay(&self.turn_id, retry_number, explicit)
        else {
            self.retry_exhausted = self.orx_retry_count > 0;
            return None;
        };
        if started.elapsed() + delay > crate::harness::ORX_RETRY_BUDGET {
            self.retry_exhausted = self.orx_retry_count > 0;
            return None;
        }
        self.orx_retry_count = retry_number;
        Some((retry_number, crate::config::paced(delay)))
    }

    pub fn orx_retry_remaining(&self) -> Option<Duration> {
        self.orx_retry_started
            .map(|started| crate::harness::ORX_RETRY_BUDGET.saturating_sub(started.elapsed()))
    }

    pub fn show_retry_status(
        &mut self,
        owner: &str,
        reason: &str,
        attempt: i64,
        max_attempts: Option<i64>,
        next_retry_at: Option<i64>,
    ) {
        if self.durable && !self.retry_started_emitted {
            self.retry_started_emitted = true;
            self.host.observer.capture(
                "chat_retry_started",
                json!({
                    "harness": self.harness,
                    "owner": owner,
                    "reason": if owner == "native" {
                        "provider_transient"
                    } else {
                        "local_control_plane"
                    },
                    "attempt": attempt,
                }),
            );
        }
        self.attempt_count = self.attempt_count.max(attempt);
        self.retry_owner = Some(owner.to_string());
        let mut part = WirePart::tool("turn-retry", "retry", "running", None);
        if let Some(state) = part.state.as_mut() {
            state.title = Some(reason.to_string());
            state.input = Some(json!({
                "retryOwner": owner,
                "attempt": attempt,
                "maximum": max_attempts,
                "nextRetryAt": next_retry_at,
                "turnId": self.turn_id,
            }));
        }
        self.upsert_part_raw(part);
        if !self.durable {
            return;
        }
        let _ = Store::open().and_then(|store| {
            store.update_chat_turn_progress(
                &*self.host.observer,
                &self.turn_id,
                "retrying",
                self.delivery_state.as_str(),
                self.attempt_count,
                next_retry_at,
            )
        });
        let _ = self.flush();
    }

    pub fn clear_retry_status(&mut self) {
        let before = self.assistant.parts.len();
        self.assistant.parts.retain(|part| part.id != "turn-retry");
        if self.assistant.parts.len() == before {
            return;
        }
        if !self.durable {
            return;
        }
        if let Ok(store) = Store::open() {
            let _ = store.update_chat_turn_progress(
                &*self.host.observer,
                &self.turn_id,
                "running",
                self.delivery_state.as_str(),
                self.attempt_count.max(1),
                None,
            );
            if self.assistant.parts.is_empty() {
                if let Ok(parts_json) = serde_json::to_value(&self.assistant.parts) {
                    let _ = store.upsert_chat_message(&StoredChatMessage {
                        id: self.assistant.id.clone(),
                        session_id: self.session_id.clone(),
                        role: self.assistant.role.clone(),
                        parts_json,
                        created_at: self.assistant.created_at,
                        completed_at: self.assistant.completed_at,
                        parent_id: self.assistant.parent_id.clone(),
                        base_native_session_id: None,
                        result_native_session_id: None,
                        result_native_message_id: None,
                        native_harness: None,
                    });
                    self.host.emit(UiEvent::ChatMessage(message_json(
                        &self.assistant,
                        &self.session_id,
                    )));
                }
            } else {
                let _ = self.flush();
            }
        }
    }

    pub fn mark_native_retry_exhausted(&mut self) {
        if self.retry_owner.as_deref() == Some("native")
            && self
                .assistant
                .parts
                .iter()
                .any(|part| part.id == "turn-retry")
        {
            self.retry_exhausted = true;
        }
    }

    fn push_turn_failure(&mut self, kind: &str, message: String, recovery_action: &str) {
        self.clear_retry_status();
        let mut part = WirePart::tool("turn-recovery", "error", "error", Some(message));
        if let Some(state) = part.state.as_mut() {
            let mut input = json!({
                "turnId": self.turn_id,
                "errorKind": kind,
                "recoveryAction": recovery_action,
                "harness": self.harness,
                "profile": self.profile,
            });
            if let Some(reset_at) = self.usage_reset_at {
                input["resetAt"] = json!(reset_at);
            }
            state.input = Some(input);
        }
        classify_turn_failure(&mut part);
        self.upsert_part_raw(part);
    }

    pub(crate) fn upsert_part_raw(&mut self, part: WirePart) {
        upsert_preserving_children(&mut self.assistant.parts, part);
    }

    fn apply_target_events(&mut self) {
        if let Some(path) = self.target_event_path.as_ref() {
            if let Ok(mut file) = std::fs::File::open(path) {
                if let Ok(length) = file.metadata().map(|metadata| metadata.len()) {
                    if length < self.target_event_offset {
                        self.target_event_offset = 0;
                    }
                    if file.seek(SeekFrom::Start(self.target_event_offset)).is_ok() {
                        let mut pending = String::new();
                        if file
                            .take(TOOL_TARGET_SCAN_BYTES as u64)
                            .read_to_string(&mut pending)
                            .is_ok()
                        {
                            if let Some(complete_end) = pending.rfind('\n').map(|index| index + 1) {
                                for line in pending[..complete_end].lines() {
                                    let Ok(event) = serde_json::from_str::<Value>(line) else {
                                        continue;
                                    };
                                    let (Some(scope), Some(command), Some(resource), Some(target)) = (
                                        event.get("scope").and_then(Value::as_str),
                                        event.get("command").and_then(Value::as_str),
                                        event.get("resource").and_then(Value::as_str),
                                        event.get("target").and_then(Value::as_str),
                                    ) else {
                                        continue;
                                    };
                                    let cwd = event
                                        .get("cwd")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default();
                                    if self.pending_target_events.len() < TOOL_TARGET_INSPECTION_CAP
                                    {
                                        self.pending_target_events.push((
                                            scope.to_string(),
                                            command.to_string(),
                                            cwd.to_string(),
                                            resource.to_string(),
                                            target.to_string(),
                                        ));
                                    }
                                }
                                self.target_event_offset += complete_end as u64;
                            }
                        }
                    }
                }
            }
        }
        let mut claimed = self
            .target_event_bindings
            .values()
            .flatten()
            .cloned()
            .collect::<HashSet<_>>();
        let mut remaining = Vec::new();
        for (scope, command, cwd, resource, target) in
            std::mem::take(&mut self.pending_target_events)
        {
            let bound = self.target_event_bindings.get(&scope).map(Vec::as_slice);
            let part_ids = attach_target_event(
                &mut self.assistant.parts,
                bound,
                &claimed,
                &command,
                &cwd,
                &resource,
                &target,
            );
            if part_ids.is_empty() {
                remaining.push((scope, command, cwd, resource, target));
                continue;
            }
            self.target_event_bindings
                .entry(scope)
                .or_insert_with(|| part_ids.clone());
            claimed.extend(part_ids);
        }
        self.pending_target_events = remaining;
    }

    pub fn persist_native_session_id(&mut self, native_id: &str) -> Result<()> {
        Store::open()?.set_chat_session_native_id(&self.session_id, Some(native_id))?;
        self.native_session_id = Some(native_id.to_string());
        self.native_fork_at = None;
        Ok(())
    }

    pub fn set_native_session_id(&mut self, native_id: &str) {
        if self.native_session_id.as_deref() == Some(native_id) && self.native_fork_at.is_none() {
            return;
        }
        self.native_session_id = Some(native_id.to_string());
        self.native_fork_at = None;
        if let Ok(store) = Store::open() {
            let _ = store.set_chat_session_native_id(&self.session_id, Some(native_id));
        }
    }

    pub fn set_title(&self, title: &str) {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        if let Ok(store) = Store::open() {
            match store.set_chat_session_title_if_placeholder(&self.session_id, title) {
                Ok(true) => {}
                _ => return,
            }
            if let Ok(Some(session)) = store.get_chat_session(&self.session_id) {
                self.host.emit(UiEvent::ChatSession {
                    session: session_json(&session, true).into(),
                });
            }
        }
    }

    pub fn report_usage(&mut self, mut usage: ContextUsage) {
        if let Some(prev) = &self.context_usage {
            if usage.context_window.is_none() {
                usage.context_window = prev.context_window;
            }
            if usage.compact_at.is_none() {
                usage.compact_at = prev.compact_at;
            }
            if usage.cache_ttl_secs.is_none() {
                usage.cache_ttl_secs = prev.cache_ttl_secs;
            }
            if usage.cache_warmed_at.is_none() {
                usage.cache_warmed_at = prev.cache_warmed_at;
            }
        }
        self.publish_usage(usage);
    }

    pub fn report_compact_at(&mut self, compact_at: Option<u64>) {
        let Some(usage) = &self.context_usage else {
            return;
        };
        if usage.compact_at != compact_at {
            self.publish_usage(ContextUsage {
                compact_at,
                ..usage.clone()
            });
        }
    }

    fn publish_usage(&mut self, usage: ContextUsage) {
        if self.context_usage.as_ref() == Some(&usage) {
            return;
        }
        if self.durable {
            let _ = Store::open().and_then(|store| {
                store.set_chat_session_context_usage(
                    &self.session_id,
                    &serde_json::to_value(&usage)?,
                )
            });
        }
        self.context_usage = Some(usage.clone());
        self.host.emit(UiEvent::ChatUsage {
            session_id: self.session_id.clone(),
            usage: Some(usage),
        });
    }

    pub fn upsert_part(&mut self, part: WirePart) {
        self.clear_retry_status();
        self.upsert_part_raw(part);
    }

    pub fn pending_steer(&self, sent: impl Fn(&SteerMessage) -> bool) -> Option<SteerMessage> {
        self.host
            .pending_steers
            .lock()
            .unwrap()
            .get(&self.session_id)?
            .iter()
            .find(|steer| sent(steer) && !self.read_steers.contains(&steer.id))
            .cloned()
    }

    pub fn record_steer(&mut self, steer: &SteerMessage) {
        self.record_steer_at(steer, self.assistant.parts.len());
    }

    pub fn record_steer_at(&mut self, steer: &SteerMessage, index: usize) {
        self.clear_retry_status();
        let part = WirePart {
            orx: steer.orx.clone(),
            ..WirePart::steer(format!("steer-{}", uuid::Uuid::new_v4()), &steer.display)
        };
        let pos = index.min(self.assistant.parts.len());
        self.assistant.parts.insert(pos, part);
        self.read_steers.push(steer.id.clone());
        if self.checkpointed {
            self.last_flush = Instant::now() - FLUSH_INTERVAL;
            self.deferred_flush = true;
            return;
        }
        if let Err(error) = self.flush() {
            eprintln!(
                "orx up: could not save a read steer in chat {}: {error}",
                self.session_id
            );
        }
    }

    pub fn upsert_part_preserving_children(&mut self, part: WirePart) {
        self.clear_retry_status();
        self.upsert_part_raw(part);
    }

    pub fn mark_final_text_tail(&mut self) {
        let ids: HashSet<_> = self
            .assistant
            .parts
            .iter()
            .rev()
            .take_while(|part| matches!(part.kind.as_str(), "text" | "reasoning"))
            .map(|part| part.id.clone())
            .collect();
        self.mark_final_text(|part| ids.contains(&part.id));
    }

    pub fn mark_final_text(&mut self, matches: impl Fn(&WirePart) -> bool) {
        for part in &mut self.assistant.parts {
            if part.kind == "text" {
                part.phase = Some(if matches(part) {
                    MessagePhase::FinalAnswer
                } else {
                    MessagePhase::Commentary
                });
            }
        }
    }

    pub fn append_part_text(&mut self, part_id: &str, delta: &str) {
        self.clear_retry_status();
        if let Some(part) = self.assistant.parts.iter_mut().find(|p| p.id == part_id) {
            let text = part.text.get_or_insert_with(String::new);
            text.push_str(delta);
        }
    }

    pub fn upsert_child(&mut self, parent_id: &str, part: WirePart) {
        self.clear_retry_status();
        if let Some(parent) = find_part_mut(&mut self.assistant.parts, parent_id) {
            upsert_preserving_children(&mut parent.children, part);
        }
    }

    pub fn append_child_text(
        &mut self,
        parent_id: &str,
        child_id: &str,
        delta: &str,
        make: impl FnOnce() -> WirePart,
    ) {
        self.clear_retry_status();
        let Some(parent) = find_part_mut(&mut self.assistant.parts, parent_id) else {
            return;
        };
        if !parent.children.iter().any(|p| p.id == child_id) {
            parent.children.push(make());
        }
        if let Some(child) = parent.children.iter_mut().find(|p| p.id == child_id) {
            child.text.get_or_insert_with(String::new).push_str(delta);
        }
    }

    pub fn push_error(&mut self, message: String) {
        let id = format!("err-{}", self.assistant.parts.len());
        self.assistant
            .parts
            .push(WirePart::tool(id, "error", "error", Some(message)));
    }

    fn flush_interval(&self) -> Duration {
        const SMALL_BYTES: usize = 64 * 1024;
        const LARGE_BYTES: usize = 512 * 1024;
        const EXTRA_MAX_MS: usize = 425;
        let bytes = self
            .last_saved
            .as_ref()
            .map_or(0, |saved| saved.parts_json.len());
        if bytes <= SMALL_BYTES {
            return FLUSH_INTERVAL;
        }
        let extra =
            ((bytes - SMALL_BYTES) * EXTRA_MAX_MS / (LARGE_BYTES - SMALL_BYTES)).min(EXTRA_MAX_MS);
        FLUSH_INTERVAL + Duration::from_millis(extra as u64)
    }

    pub fn maybe_flush(&mut self) {
        let tool_states = tool_state_signature(&self.assistant.parts);
        let unattempted_state = tool_states != self.last_flushed_tool_states
            && tool_states != self.last_attempted_tool_states;
        if unattempted_state || self.last_flush.elapsed() >= self.flush_interval() {
            self.last_attempted_tool_states = tool_states;
            let _ = self.flush();
        } else {
            self.deferred_flush = true;
        }
    }

    pub fn flush_due(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let interval = self.flush_interval();
        let reply = self.deferred_flush.then(|| self.last_flush + interval);
        let due = reply.into_iter().chain(self.retry_delivery_at).min();
        async move {
            match due {
                Some(due) => tokio::time::sleep_until(due.into()).await,
                None => std::future::pending().await,
            }
        }
    }

    pub fn maybe_flush_at(
        &mut self,
        keeper: &crate::keep::KeptHandle,
        offset: u64,
        state: &impl Serialize,
    ) {
        let tool_states = tool_state_signature(&self.assistant.parts);
        let unattempted_state = tool_states != self.last_flushed_tool_states
            && tool_states != self.last_attempted_tool_states;
        if unattempted_state || self.last_flush.elapsed() >= self.flush_interval() {
            self.last_attempted_tool_states = tool_states;
            if let Err(error) = self.flush_at(keeper, offset, state) {
                eprintln!("orx up: could not save turn {}: {error:#}", self.turn_id);
            }
        } else {
            self.deferred_flush = true;
        }
    }

    pub fn flush_at(
        &mut self,
        keeper: &crate::keep::KeptHandle,
        offset: u64,
        state: &impl Serialize,
    ) -> Result<()> {
        let state_json = json!({
            "ctx": self.ctx_checkpoint(),
            "harness": state,
        });
        self.flush_with(crate::store::TurnCheckpointWrite::Set {
            turn_id: &self.turn_id.clone(),
            keep_id: keeper.id(),
            offset,
            state_json: &state_json,
        })?;
        self.checkpointed = true;
        keeper.ack(offset);
        Ok(())
    }

    fn ctx_checkpoint(&self) -> CtxCheckpoint {
        CtxCheckpoint {
            delivery_state: Some(self.delivery_state),
            attempt_count: self.attempt_count,
            usage_execution_id: self.usage_execution_id.clone(),
            native_message_models: self.native_message_models.clone(),
            native_usage_scopes: self.native_usage_scopes.clone(),
            retry_owner: self.retry_owner.clone(),
            retry_started_emitted: self.retry_started_emitted,
            retry_exhausted: self.retry_exhausted,
            orx_retry_count: self.orx_retry_count,
            terminal_error: self.terminal_error.clone(),
            native_session_id: self.native_session_id.clone(),
            native_message_id: self.native_message_id.clone(),
            context_usage: self.context_usage.clone(),
            target_event_offset: self.target_event_offset,
            pending_target_events: self.pending_target_events.clone(),
            target_event_bindings: self.target_event_bindings.clone(),
            continuation: self.continuation,
        }
    }

    pub(crate) fn restore_checkpoint(
        &mut self,
        checkpoint: &crate::store::StoredTurnCheckpoint,
    ) -> Result<()> {
        let mut state = checkpoint.state_json.clone();
        let ctx: CtxCheckpoint = serde_json::from_value(state["ctx"].take()).map_err(|error| {
            anyhow!(
                "turn {} has an unreadable checkpoint: {error}",
                self.turn_id
            )
        })?;
        if let Some(delivery_state) = ctx.delivery_state {
            self.delivery_state = delivery_state;
        }
        self.attempt_count = ctx.attempt_count;
        if !ctx.usage_execution_id.is_empty() {
            self.usage_execution_id = ctx.usage_execution_id;
        }
        self.native_message_models = ctx.native_message_models;
        self.native_usage_scopes = ctx.native_usage_scopes;
        self.retry_owner = ctx.retry_owner;
        self.retry_started_emitted = ctx.retry_started_emitted;
        self.retry_exhausted = ctx.retry_exhausted;
        self.orx_retry_count = ctx.orx_retry_count;
        self.terminal_error = ctx.terminal_error;
        self.native_session_id = ctx.native_session_id.or(self.native_session_id.take());
        self.native_message_id = ctx.native_message_id;
        self.context_usage = ctx.context_usage.or(self.context_usage.take());
        self.target_event_offset = ctx.target_event_offset;
        self.pending_target_events = ctx.pending_target_events;
        self.target_event_bindings = ctx.target_event_bindings;
        self.continuation = ctx.continuation;
        self.checkpointed = true;
        self.resume = Some(Resume {
            keep_id: checkpoint.keep_id.clone(),
            offset: checkpoint.offset,
            state: state["harness"].take(),
        });
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        let turn_id = self.turn_id.clone();
        let stale = self.checkpointed && self.deferred_flush;
        let checkpoint = if stale {
            crate::store::TurnCheckpointWrite::Clear { turn_id: &turn_id }
        } else {
            crate::store::TurnCheckpointWrite::Keep
        };
        self.flush_with(checkpoint)?;
        self.checkpointed &= !stale;
        Ok(())
    }

    fn flush_with(&mut self, checkpoint: crate::store::TurnCheckpointWrite<'_>) -> Result<()> {
        self.save(checkpoint)?;
        let host = self.host.clone();
        let session_id = self.session_id.clone();
        self.read_steers
            .retain(|id| !host.forget_steer(&session_id, id));
        Ok(())
    }

    pub fn save(&mut self, checkpoint: crate::store::TurnCheckpointWrite<'_>) -> Result<()> {
        self.last_flush = Instant::now();
        self.deferred_flush = false;
        if self
            .retry_delivery_at
            .is_some_and(|at| self.last_flush >= at)
        {
            self.mark_delivery(self.delivery_state);
        }
        if self.assistant.parts.is_empty() {
            return Store::open()?.write_chat_turn_checkpoint(checkpoint);
        }
        self.apply_target_events();
        cap_tool_parts(&mut self.assistant.parts);
        let store = Store::open()?;
        // A prompt card the harness surfaced mid-turn (opencode's inline
        // permission/question) may be answered *while the turn is still running*
        // — `respond` flips its `resolved` flag on the persisted message from a
        // different task. This in-memory copy still has it `false`, so a naive
        // rewrite would revert the card to actionable. Carry forward any
        // already-resolved flag from the store, then persist — under `msg_write`
        // so the read+write is atomic against a concurrent `mark_prompt_resolved`
        // (else that reconcile-then-clobber is a lost update). Only pay the lock
        // when this message actually carries a prompt part.
        let has_prompt = self.assistant.parts.iter().any(|p| p.prompt.is_some());
        {
            let host = self.host.clone();
            let _guard = has_prompt.then(|| host.msg_write.lock().unwrap());
            let stored = if has_prompt || self.last_saved.is_none() {
                store.get_chat_message(&self.assistant.id)?
            } else {
                None
            };
            if has_prompt {
                self.adopt_resolved_prompts(stored.as_ref());
            }
            let parts = serde_json::to_value(&self.assistant.parts)?;
            let snapshot = SavedMessageSnapshot {
                parts_json: parts.to_string(),
                completed_at: self.assistant.completed_at,
                result_native_session_id: self.native_session_id.clone(),
                result_native_message_id: self.native_message_id.clone(),
                native_harness: self.harness.clone(),
            };
            let unchanged = if has_prompt || self.last_saved.is_none() {
                stored.as_ref().is_some_and(|stored| {
                    stored.parts_json == parts
                        && stored.completed_at == snapshot.completed_at
                        && stored.result_native_session_id == snapshot.result_native_session_id
                        && stored.result_native_message_id == snapshot.result_native_message_id
                        && stored.native_harness.as_deref()
                            == Some(snapshot.native_harness.as_str())
                })
            } else {
                self.last_saved.as_ref() == Some(&snapshot)
            };
            if unchanged {
                store.write_chat_turn_checkpoint(checkpoint)?;
            } else {
                let mut wire_assistant = self.assistant.clone();
                wire_assistant.parent_id = store.upsert_chat_message_with_checkpoint(
                    &StoredChatMessage {
                        id: wire_assistant.id.clone(),
                        session_id: self.session_id.clone(),
                        role: wire_assistant.role.clone(),
                        parts_json: parts,
                        created_at: wire_assistant.created_at,
                        completed_at: wire_assistant.completed_at,
                        parent_id: None,
                        base_native_session_id: None,
                        result_native_session_id: self.native_session_id.clone(),
                        result_native_message_id: self.native_message_id.clone(),
                        native_harness: Some(self.harness.clone()),
                    },
                    checkpoint,
                )?;
                self.host.emit(UiEvent::ChatMessage(message_json(
                    &wire_assistant,
                    &self.session_id,
                )));
            }
            self.last_saved = Some(snapshot);
        }
        let asking = self.assistant.parts.iter().find_map(|part| {
            part.prompt
                .as_ref()
                .filter(|prompt| !prompt.resolved)
                .map(|prompt| prompt.kind.clone())
        });
        if asking != self.asking {
            if let Some(session) = store.get_chat_session(&self.session_id)? {
                self.host.emit(UiEvent::ChatSession {
                    session: session_json(&session, true).into(),
                });
            }
            self.asking = asking;
        }
        self.last_flushed_tool_states = tool_state_signature(&self.assistant.parts);
        self.last_attempted_tool_states = self.last_flushed_tool_states.clone();
        Ok(())
    }

    fn adopt_resolved_prompts(&mut self, stored: Option<&StoredChatMessage>) {
        let Some(stored) = stored else {
            return;
        };
        let persisted = stored_parts(stored);
        for part in self.assistant.parts.iter_mut() {
            let Some(prompt) = part.prompt.as_mut() else {
                continue;
            };
            let stored_prompt = persisted
                .iter()
                .find(|p| p.id == part.id)
                .and_then(|p| p.prompt.as_ref());
            let Some(stored_prompt) = stored_prompt.filter(|p| p.resolved) else {
                continue;
            };
            prompt.resolved = true;
            if prompt.answers.is_empty()
                && prompt.approved.is_none()
                && prompt.note.is_none()
                && prompt.annotations.is_empty()
            {
                prompt.answers = stored_prompt.answers.clone();
                prompt.approved = stored_prompt.approved;
                prompt.note = stored_prompt.note.clone();
                prompt.annotations = stored_prompt.annotations.clone();
                prompt.answered_by = stored_prompt.answered_by.clone();
            }
        }
    }
}

/// The agent and the first two turns of a chat in a new project that has no
/// name yet, or `None` once the chat is past its second turn or its project is
/// named.
fn project_name_input(
    session_id: &str,
) -> Option<(String, Option<String>, Option<String>, String)> {
    const MESSAGE_CAP: usize = 600;
    let store = Store::open().ok()?;
    let session = store.get_chat_session(session_id).ok().flatten()?;
    if session.side_parent_session_id.is_some() {
        return None;
    }
    let project = store
        .get_local_project(&session.project_id)
        .ok()
        .flatten()?;
    if !project.is_unnamed_scratch() || store.suggested_project_name(session_id).ok()?.is_some() {
        return None;
    }
    let messages = store.list_chat_messages(session_id).ok()?;
    let path = active_path(&messages, session.active_leaf_id.as_deref());
    let turns = path.iter().filter(|message| message.role == "user").count();
    if turns == 0 || turns > 2 {
        return None;
    }
    let conversation: Vec<String> = path
        .iter()
        .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
        .filter_map(|message| {
            let text: String = delegation::message_text(message)
                .chars()
                .take(MESSAGE_CAP)
                .collect();
            (!text.is_empty()).then(|| format!("{}: {text}", message.role))
        })
        .collect();
    Some((
        session.harness,
        session.model,
        session.profile_id,
        conversation.join("\n\n"),
    ))
}

pub fn active_path<'a>(
    messages: &'a [StoredChatMessage],
    leaf: Option<&str>,
) -> Vec<&'a StoredChatMessage> {
    let Some(mut current) = leaf.and_then(|id| messages.iter().find(|m| m.id == id)) else {
        return messages.iter().collect();
    };
    let mut path = vec![current];
    while let Some(parent) = current.parent_id.as_deref() {
        let Some(found) = messages.iter().find(|m| m.id == parent) else {
            break;
        };
        current = found;
        path.push(current);
    }
    path.reverse();
    path
}

pub fn side_chat_context<'a>(
    parent: &str,
    messages: impl IntoIterator<Item = &'a StoredChatMessage>,
) -> Option<String> {
    let snapshot = handoff::snapshot(messages, handoff::budget(None));
    (!snapshot.is_empty()).then(|| format!(
        "<orx-side-chat-context>\nThis is a side chat branched from chat `{parent}`, which may still be running in this same worktree and may have moved on since. Below is that chat as of when this side chat opened; before answering about where that chat is now, call `read {{\"chatId\":\"{parent}\"}}`. Do not modify files unless the user asks.\n{snapshot}\n</orx-side-chat-context>"
    ))
}

pub(super) fn is_reseeded_compaction(message: &StoredChatMessage) -> bool {
    stored_to_wire(message).parts.iter().any(|part| {
        part.tool.as_deref() == Some(COMPACTED_TOOL)
            && part.state.as_ref().is_some_and(|state| {
                state.status == "completed"
                    && state
                        .input
                        .as_ref()
                        .and_then(|input| input.get("reseeded"))
                        .and_then(Value::as_bool)
                        == Some(true)
            })
    })
}

fn effective_bootstrap_context(
    store: &Store,
    session: &StoredChatSession,
) -> Result<Option<String>> {
    if let Some(context) = &session.bootstrap_context {
        let messages = store.list_chat_messages(&session.id)?;
        let compacted = messages
            .iter()
            .rev()
            .find(|message| is_reseeded_compaction(message))
            .or_else(|| {
                messages.iter().rev().find(|message| {
                    stored_to_wire(message).parts.iter().any(|part| {
                        part.tool.as_deref() == Some(COMPACTED_TOOL)
                            && part
                                .state
                                .as_ref()
                                .is_some_and(|state| state.status == "completed")
                    })
                })
            });
        let retained = compacted.is_none_or(|compacted| {
            session.active_leaf_id.as_deref().is_some_and(|leaf| {
                active_path(&messages, Some(leaf))
                    .iter()
                    .any(|message| message.id == compacted.id)
            })
        });
        if retained {
            return Ok(Some(context.clone()));
        }
    }
    let (Some(parent), Some(leaf)) = (
        &session.side_parent_session_id,
        &session.side_parent_leaf_id,
    ) else {
        return Ok(None);
    };
    let messages = store.list_chat_messages(parent)?;
    if !messages.iter().any(|message| &message.id == leaf) {
        return Err(anyhow!("side chat parent context is unavailable"));
    }
    Ok(side_chat_context(
        parent,
        active_path(&messages, Some(leaf)),
    ))
}

pub fn list_messages(session_id: &str) -> Result<Vec<WireMessage>> {
    let store = Store::open()?;
    Ok(store
        .list_chat_messages(session_id)?
        .iter()
        .map(stored_to_wire)
        .collect())
}

fn materialize_unfinished_turns(
    store: &Store,
    turns: Vec<StoredChatTurn>,
) -> Result<Vec<(String, WireMessage)>> {
    let mut messages = Vec::new();
    for turn in turns {
        let action = turn.recovery_action.as_deref().unwrap_or({
            if matches!(turn.delivery_state.as_str(), "not_sent" | "rejected") {
                "retry"
            } else {
                "continue"
            }
        });
        let mut message = match store.get_chat_message(&turn.assistant_message_id)? {
            Some(stored) => stored_to_wire(&stored),
            None => {
                let parent_id = match &turn.user_message_id {
                    Some(id) => Some(id.clone()),
                    None => store
                        .get_chat_session(&turn.session_id)?
                        .and_then(|session| session.active_leaf_id),
                };
                WireMessage {
                    id: turn.assistant_message_id.clone(),
                    role: "assistant".into(),
                    parts: Vec::new(),
                    created_at: turn.created_at,
                    completed_at: None,
                    parent_id,
                }
            }
        };
        message.parts.retain(|part| part.id != "turn-retry");
        let mut part = WirePart::tool(
            "turn-recovery",
            "error",
            "error",
            turn.error_message.clone(),
        );
        if let Some(state) = part.state.as_mut() {
            state.input = Some(json!({
                "turnId": turn.id,
                "errorKind": turn.error_kind,
                "recoveryAction": action,
            }));
        }
        upsert_preserving_children(&mut message.parts, part);
        let stored = StoredChatMessage {
            id: message.id.clone(),
            session_id: turn.session_id.clone(),
            role: message.role.clone(),
            parts_json: serde_json::to_value(&message.parts)?,
            created_at: message.created_at,
            completed_at: message.completed_at,
            parent_id: message.parent_id.clone(),
            base_native_session_id: None,
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: None,
        };
        if store.upsert_chat_recovery_message_if_actionable(&turn.id, &stored)? {
            messages.push((turn.session_id, message));
        }
    }
    Ok(messages)
}

#[derive(PartialEq, Eq)]
pub enum StopMode {
    Cancel,
    Hold,
    User,
    LeaseLost(String),
    Shutdown,
    TakeOver(String),
}

pub const CHAT_SESSION_ENV: &str = "ORX_CHAT_SESSION_ID";

pub const CHAT_HARNESS_ENV: &str = "ORX_CHAT_HARNESS";

pub const UP_PORT_ENV: &str = "ORX_UP_PORT";

pub const UP_VERSION_ENV: &str = "ORX_UP_VERSION";

pub const UP_AUTH_TOKEN_ENV: &str = "ORX_UP_AUTH_TOKEN";

static UP_AUTH_TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn set_up_auth_token(token: String) {
    let _ = UP_AUTH_TOKEN.set(token);
}

pub(crate) fn up_auth_token() -> Option<&'static str> {
    UP_AUTH_TOKEN.get().map(String::as_str)
}

const BIN_DIR_ENV: &str = "ORX_BIN_DIR";

/// Re-front [`BIN_DIR_ENV`] on `PATH` once the user's own startup file has run:
/// a profile prepending its bin dir, or macOS `path_helper`, would otherwise
/// pick which `orx` an agent's `orx …` reaches. Every zsh mode and every
/// non-interactive bash sources a file this rides on; an interactive bash
/// ignores `BASH_ENV`. A harness that snapshots the user's shell inherits the
/// guarded order, because capturing the snapshot runs these same files.
const PATH_GUARD: &str =
    "if [ -n \"${ORX_BIN_DIR-}\" ] && [ \"${PATH%%:*}\" != \"$ORX_BIN_DIR\" ]; then\n\
     export PATH=\"$ORX_BIN_DIR${PATH:+:$PATH}\"\n\
     fi\n";

fn shell_single_quote(path: &std::path::Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

fn zsh_startup_wrapper(name: &str) -> String {
    format!(
        "_ORX_CHAT_SHIM_ZDOTDIR=$ZDOTDIR\n\
         ZDOTDIR=$_ORX_CHAT_USER_ZDOTDIR\n\
         [[ -r \"$ZDOTDIR/{name}\" ]] && source \"$ZDOTDIR/{name}\"\n\
         _ORX_CHAT_USER_ZDOTDIR=$ZDOTDIR\n\
         ZDOTDIR=$_ORX_CHAT_SHIM_ZDOTDIR\n"
    ) + PATH_GUARD
}

fn zshenv_hook(original_zdotdir: &std::path::Path) -> String {
    format!(
        "_ORX_CHAT_SHIM_ZDOTDIR=$ZDOTDIR\n\
         _ORX_CHAT_USER_ZDOTDIR={}\n\
         ZDOTDIR=$_ORX_CHAT_USER_ZDOTDIR\n\
         [[ -r \"$ZDOTDIR/.zshenv\" ]] && source \"$ZDOTDIR/.zshenv\"\n\
         _ORX_CHAT_USER_ZDOTDIR=$ZDOTDIR\n\
         ZDOTDIR=$_ORX_CHAT_SHIM_ZDOTDIR\n\
         [[ -r \"$ZDOTDIR/{CHAT_SHELL_ENV}\" ]] && source \"$ZDOTDIR/{CHAT_SHELL_ENV}\"\n\
         export ORX_CHAT_TOOL_SCOPE=\"zsh-$$\"\n\
         export ORX_CHAT_TOOL_COMMAND=\"${{ZSH_EXECUTION_STRING-}}\"\n\
         if [[ -z \"${{ORX_CHAT_TARGET_FILE-}}\" && -r \"${{ORX_CHAT_TARGET_POINTER-}}\" ]]; then\n\
           export ORX_CHAT_TARGET_FILE=$(<\"$ORX_CHAT_TARGET_POINTER\")\n\
         elif [[ -z \"${{ORX_CHAT_TARGET_FILE-}}\" ]]; then\n\
           unset ORX_CHAT_TARGET_FILE\n\
         fi\n",
        shell_single_quote(original_zdotdir)
    ) + PATH_GUARD
}

fn bash_env_hook(original: Option<String>) -> String {
    let source = original
        .map(|value| {
            format!(
                "_ORX_CHAT_USER_BASH_ENV={}\n\
                 eval \"_ORX_CHAT_USER_BASH_ENV=\\\"$_ORX_CHAT_USER_BASH_ENV\\\"\"\n\
                 [[ -r \"$_ORX_CHAT_USER_BASH_ENV\" ]] && source \"$_ORX_CHAT_USER_BASH_ENV\"\n",
                shell_single_quote(std::path::Path::new(&value))
            )
        })
        .unwrap_or_default();
    format!(
        "{source}\
         [[ -r \"${{BASH_ENV%/*}}/{CHAT_SHELL_ENV}\" ]] && source \"${{BASH_ENV%/*}}/{CHAT_SHELL_ENV}\"\n\
         export ORX_CHAT_TOOL_SCOPE=\"bash-$$\"\n\
         export ORX_CHAT_TOOL_COMMAND=\"${{BASH_EXECUTION_STRING-}}\"\n\
         if [[ -z \"${{ORX_CHAT_TARGET_FILE-}}\" && -r \"${{ORX_CHAT_TARGET_POINTER-}}\" ]]; then\n\
           export ORX_CHAT_TARGET_FILE=$(<\"$ORX_CHAT_TARGET_POINTER\")\n\
         elif [[ -z \"${{ORX_CHAT_TARGET_FILE-}}\" ]]; then\n\
           unset ORX_CHAT_TARGET_FILE\n\
         fi\n"
    ) + PATH_GUARD
}

fn child_env_value(key: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(key).or_else(|| {
        crate::config::list_synced_env()
            .into_iter()
            .find_map(|(candidate, value)| (candidate == key).then(|| value.into()))
    })
}

pub fn set_chat_session_env(
    cmd: &mut tokio::process::Command,
    session_id: &str,
    harness: &str,
    up_port: Option<u16>,
) -> crate::error::Result<()> {
    let data_dir = crate::data_dir::canonical_data_dir().map_err(|error| {
        anyhow!("The agent could not be given this dashboard's data directory: {error:#}")
    })?;
    let project_vars = Store::open_read_only(data_dir.clone())
        .and_then(|store| match store.get_chat_session(session_id)? {
            Some(session) => store.project_env(&session.project_id),
            None => Ok(Vec::new()),
        })
        .map_err(|error| {
            anyhow!("The agent could not be given this project's variables: {error:#}")
        })?;
    for var in project_vars {
        if crate::shell_env::var(&var.key).is_none() {
            cmd.env(var.key, var.value);
        }
    }
    cmd.env(CHAT_SESSION_ENV, session_id);
    cmd.env(CHAT_HARNESS_ENV, harness);
    cmd.env("ORX_DATA_DIR", data_dir);
    cmd.env(LOCAL_SESSION_ENV, "1");
    cmd.env("ORX_SESSION_ID", session_id);
    cmd.env("ORX_AGENT_TOKEN", delegation::agent_token(session_id));
    match up_port {
        Some(port) => {
            cmd.env(UP_PORT_ENV, port.to_string());
            cmd.env(UP_VERSION_ENV, env!("CARGO_PKG_VERSION"));
        }
        None => {
            cmd.env_remove(UP_PORT_ENV);
            cmd.env_remove(UP_VERSION_ENV);
        }
    }
    match up_auth_token() {
        Some(token) => {
            cmd.env(UP_AUTH_TOKEN_ENV, token);
        }
        None => {
            cmd.env_remove(UP_AUTH_TOKEN_ENV);
        }
    }
    // PATH_GUARD joins on `:`, which a drive letter splits; on Windows only prepare_env's
    // fronting applies.
    #[cfg(windows)]
    cmd.env_remove(BIN_DIR_ENV);
    #[cfg(not(windows))]
    match orx_bin_dir() {
        Some(dir) => {
            cmd.env(BIN_DIR_ENV, dir);
        }
        None => {
            cmd.env_remove(BIN_DIR_ENV);
        }
    }
    cmd.env_remove(CHAT_TARGET_FILE_ENV);
    cmd.env_remove(CHAT_TARGET_POINTER_ENV);

    let shell_dir = shell_hook_dir(session_id);
    if std::fs::create_dir_all(&shell_dir).is_err() {
        return Ok(());
    }
    match std::fs::remove_file(shell_dir.join(CHAT_SHELL_ENV)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(anyhow!(
                "could not clear {}: {error}",
                shell_dir.join(CHAT_SHELL_ENV).display()
            ))
        }
        _ => {}
    }
    let original_zdotdir = child_env_value("ZDOTDIR")
        .map(PathBuf::from)
        .or_else(crate::config::home_dir);
    let Some(original_zdotdir) = original_zdotdir else {
        return Ok(());
    };
    let pointer = target_event_pointer(session_id);
    let zshenv = zshenv_hook(&original_zdotdir);
    let mut hooks = vec![(".zshenv", zshenv)];
    hooks.extend(
        [".zprofile", ".zshrc", ".zlogin", ".zlogout"]
            .into_iter()
            .map(|name| (name, zsh_startup_wrapper(name))),
    );
    if hooks
        .iter()
        .any(|(name, contents)| std::fs::write(shell_dir.join(name), contents).is_err())
    {
        return Ok(());
    }

    let bash_env = shell_dir.join("bash_env");
    let original_bash_env =
        child_env_value("BASH_ENV").map(|value| value.to_string_lossy().into_owned());
    let bash_hook = bash_env_hook(original_bash_env);
    if std::fs::write(&bash_env, bash_hook).is_err() {
        return Ok(());
    }

    cmd.env(CHAT_TARGET_POINTER_ENV, pointer);
    cmd.env("ZDOTDIR", shell_dir);
    cmd.env("BASH_ENV", bash_env);
    Ok(())
}

pub fn launching_chat_session() -> Option<String> {
    std::env::var(CHAT_SESSION_ENV)
        .ok()
        .filter(|s| !s.is_empty())
}

pub fn launching_chat_harness() -> Option<String> {
    std::env::var(CHAT_HARNESS_ENV)
        .ok()
        .filter(|harness| !harness.is_empty())
}

pub fn trusted_up_port() -> Result<Option<u16>> {
    if !in_local_session() {
        return Ok(None);
    }
    let raw = std::env::var(UP_PORT_ENV).map_err(|_| {
        anyhow!("This agent session lost its link to the orx up server; restart `orx up`.")
    })?;
    let port = raw
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| {
            anyhow!("This agent session has an invalid orx up link; restart `orx up`.")
        })?;
    Ok(Some(port))
}

pub fn harness_log(name: &str) -> Result<std::fs::File> {
    let path = harness_log_path(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("Could not create {}: {}", parent.display(), e))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&path)
        .map_err(|e| anyhow!("Could not open {}: {}", path.display(), e))
}

pub(crate) fn harness_log_path(name: &str) -> PathBuf {
    crate::store::data_dir().join(format!("agent-{name}.log"))
}
