use sha2::{Digest as _, Sha256};
use std::sync::OnceLock;

use super::{stored_to_wire, MessagePhase, OrxKind, OrxSource, WirePart, WirePrompt};
use crate::error::{anyhow, Result};
use crate::store::{Store, StoredChatMessage, StoredChatSession};

pub const WAIT_MAX_SECONDS: u64 = 1800;

pub const TOOL_TIMEOUT_SECONDS: u64 = WAIT_MAX_SECONDS + 60;

static AGENT_KEY: OnceLock<String> = OnceLock::new();

pub fn set_agent_key(key: String) {
    let _ = AGENT_KEY.set(key);
}

pub fn agent_token(session_id: &str) -> String {
    let key = AGENT_KEY.get_or_init(|| format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4()));
    Sha256::digest(format!("{key}:{session_id}").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub struct McpServer {
    pub command: String,
    pub args: [&'static str; 1],
    pub env: [(&'static str, String); 3],
}

pub fn mcp_server(session_id: &str, up_port: u16) -> Result<McpServer> {
    let command = crate::paths::spawnable_exe()
        .map_err(|e| anyhow!("cannot resolve the orx binary for its MCP server: {e}"))?;
    Ok(McpServer {
        command: command.to_string_lossy().into_owned(),
        args: ["mcp"],
        env: [
            ("ORX_UP_PORT", up_port.to_string()),
            ("ORX_SESSION_ID", session_id.to_string()),
            ("ORX_AGENT_TOKEN", agent_token(session_id)),
        ],
    })
}

pub fn delegate_prompt_cache_ttl() -> Option<String> {
    let var = |key: &str| {
        crate::shell_env::var(key)
            .map(|value| value.to_string_lossy().into_owned())
            .or_else(|| {
                crate::config::list_synced_env()
                    .into_iter()
                    .find_map(|(name, value)| (name == key).then_some(value))
            })
    };
    if var("CLAUDE_CODE_PROMPT_CACHE_TTL").is_some() {
        return None;
    }
    Some(
        var("CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL").unwrap_or_else(|| {
            let one_hour = var("ENABLE_PROMPT_CACHING_1H").is_some_and(|v| v == "1" || v == "true");
            if one_hour { "1h" } else { "5m" }.to_string()
        }),
    )
}

pub fn message_text(message: &StoredChatMessage) -> String {
    let parts = stored_to_wire(message).parts;
    let text = |part: &WirePart| part.text.clone().filter(|_| part.kind == "text");
    let chosen: Vec<String> = if message.role != "assistant" {
        parts.iter().filter_map(text).collect()
    } else {
        let finals: Vec<String> = parts
            .iter()
            .filter(|part| part.phase == Some(MessagePhase::FinalAnswer))
            .filter_map(text)
            .collect();
        if finals.is_empty() {
            let mut tail: Vec<String> = parts
                .iter()
                .rev()
                .take_while(|part| matches!(part.kind.as_str(), "text" | "reasoning"))
                .filter_map(text)
                .collect();
            tail.reverse();
            tail
        } else {
            finals
        }
    };
    chosen.join("\n\n").trim().to_string()
}

pub const REF_HEX: usize = 8;

pub fn message_ref(message_id: &str) -> String {
    let len = "msg_".len() + REF_HEX;
    message_id.get(..len).unwrap_or(message_id).to_string()
}

pub fn author(message: &StoredChatMessage) -> String {
    let source = stored_to_wire(message)
        .parts
        .into_iter()
        .find_map(|part| part.orx);
    match source {
        Some(OrxSource {
            from: Some(from),
            kind: OrxKind::Task | OrxKind::Message | OrxKind::Answer | OrxKind::Question,
            ..
        }) => format!("chat `{from}`'s agent"),
        Some(_) => "orx".into(),
        None if message.role == "user" => "the user".into(),
        None => message
            .native_harness
            .as_ref()
            .map(|harness| format!("assistant ({harness})"))
            .unwrap_or_else(|| "assistant".into()),
    }
}

const ANSWER_PREVIEW_CHARS: usize = 200;

pub fn answer(store: &Store, assistant_message_id: &str) -> Result<String> {
    Ok(store
        .get_chat_message(assistant_message_id)?
        .map(|message| message_text(&message))
        .unwrap_or_default())
}

#[derive(Clone)]
pub struct PendingPrompt {
    pub id: String,
    pub prompt: WirePrompt,
}

impl PendingPrompt {
    pub fn kind(&self) -> &str {
        if self.prompt.plan_exit {
            "plan"
        } else {
            &self.prompt.kind
        }
    }

    pub fn awaits(&self) -> String {
        if self.kind() == "env" {
            let names: Vec<String> = self
                .prompt
                .variables
                .iter()
                .map(|var| format!("`{}`", var.name))
                .collect();
            return format!("set {}", names.join(", "));
        }
        if self.kind() == "question" {
            return "answer its question".into();
        }
        format!(
            "approve {}",
            self.prompt.tool.as_deref().unwrap_or("a step")
        )
    }
}

pub fn pending_prompt(store: &Store, session_id: &str) -> Result<Option<PendingPrompt>> {
    let Some(turn) = store.latest_chat_turn(session_id)? else {
        return Ok(None);
    };
    let mut messages = store.list_chat_messages_since(session_id, turn.created_at)?;
    messages
        .retain(|message| message.role == "assistant" && message.id != turn.assistant_message_id);
    messages.extend(store.get_chat_message(&turn.assistant_message_id)?);
    Ok(messages.iter().find_map(|message| {
        stored_to_wire(message).parts.into_iter().find_map(|part| {
            let prompt = part.prompt.filter(|prompt| !prompt.resolved)?;
            Some(PendingPrompt {
                id: part.id,
                prompt,
            })
        })
    }))
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Delegate {
    pub parent_id: String,
    pub depth: u32,
    pub notifies: bool,
    pub state: Option<String>,
    pub answer: Option<String>,
    pub error: Option<String>,
    pub asking: Option<String>,
}

pub fn session_links(store: &Store, session: &StoredChatSession) -> Result<Option<Delegate>> {
    let delegation = store.delegation(&session.id)?;
    let Some(parent) = delegation.parent else {
        return Ok(None);
    };
    let notifies = store
        .list_chat_subscriptions(Some(&parent))?
        .into_iter()
        .any(|sub| sub.target_session_id == session.id && !sub.paused);
    let turn = store.latest_chat_turn(&session.id)?;
    let answer = turn
        .as_ref()
        .filter(|turn| turn.state != "running")
        .map(|turn| answer(store, &turn.assistant_message_id))
        .transpose()?
        .filter(|answer| !answer.is_empty())
        .map(|answer| preview(&answer));
    let error = turn
        .as_ref()
        .filter(|turn| turn.state == "failed")
        .and_then(|turn| turn.error_message.as_deref())
        .map(preview);
    let asking = pending_prompt(store, &session.id)?.map(|pending| pending.kind().to_string());
    Ok(Some(Delegate {
        parent_id: parent,
        depth: delegation.depth,
        notifies,
        state: turn.map(|turn| turn.state),
        answer,
        error,
        asking,
    }))
}

pub fn preview(text: &str) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let line = line
        .trim_start_matches(['#', '>', '-', '*', '_', ' '])
        .trim_end_matches(['#', '*', '_', ' ']);
    line.chars().take(ANSWER_PREVIEW_CHARS).collect()
}
