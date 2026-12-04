use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use super::{ChatHost, WirePart};
use crate::error::Result;
use crate::local::harness::{Harness, OneShot, OneShotQuality};
use crate::store::{is_terminal_status, Store, StoredChatMessage};

const TIMEOUT: Duration = Duration::from_secs(45);
const MAX_REPLIES: usize = 3;
const MAX_REPLY_CHARS: usize = 80;
const REPLY_TAIL_CHARS: usize = 3500;
const EARLIER_MESSAGES: usize = 4;
const EARLIER_CHARS: usize = 1200;
const RUNS_SHOWN: usize = 6;
const VOICE_MESSAGES: usize = 30;
const VOICE_MAX_CHARS: usize = 140;

const SYSTEM: &str = include_str!("suggestions_prompt.md");

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReplySuggestions {
    pub message_id: String,
    pub replies: Vec<String>,
    pub check_in: bool,
}

pub(super) type Suggested = std::sync::Mutex<HashMap<String, ReplySuggestions>>;

pub struct FinishedTurn {
    pub session_id: String,
    pub message_id: String,
    pub reply: String,
    pub harness: String,
    pub model: Option<String>,
    pub profile: Option<String>,
}

impl ChatHost {
    pub fn reply_suggestions(&self, session_id: &str) -> Option<ReplySuggestions> {
        self.suggested.lock().unwrap().get(session_id).cloned()
    }

    pub(super) fn clear_reply_suggestions(&self, session_id: &str) {
        if self.suggested.lock().unwrap().remove(session_id).is_some() {
            self.emit_suggestions(session_id, None);
        }
    }

    fn emit_suggestions(&self, session_id: &str, suggestions: Option<&ReplySuggestions>) {
        self.emit(
            "chat.suggestions",
            json!({ "sessionId": session_id, "suggestions": suggestions }),
        );
    }

    pub(super) fn spawn_reply_suggestions(self: &Arc<Self>, turn: FinishedTurn) {
        let host = self.clone();
        tokio::spawn(async move {
            let session_id = turn.session_id.clone();
            let suggestions = match suggest(turn).await {
                Ok(Some(suggestions)) => suggestions,
                Ok(None) => return,
                Err(error) => {
                    eprintln!("orx up: reply suggestions for chat {session_id}: {error:#}");
                    return;
                }
            };
            if host.is_busy(&session_id).await {
                return;
            }
            host.suggested
                .lock()
                .unwrap()
                .insert(session_id.clone(), suggestions.clone());
            if host.is_busy(&session_id).await {
                host.suggested.lock().unwrap().remove(&session_id);
                return;
            }
            host.emit_suggestions(&session_id, Some(&suggestions));
        });
    }
}

async fn suggest(turn: FinishedTurn) -> Result<Option<ReplySuggestions>> {
    let (prompt, check_in) = {
        let store = Store::open()?;
        if !store.ui_state()?.reply_suggestions
            || store.delegation(&turn.session_id)?.parent.is_some()
            || store
                .get_swarm_member_by_session(&turn.session_id)?
                .is_some()
        {
            return Ok(None);
        }
        let Some(session) = store.get_chat_session(&turn.session_id)? else {
            return Ok(None);
        };
        let runs = store.list_runs_by_project(&session.project_id)?;
        let check_in = runs.iter().any(|run| {
            !is_terminal_status(&run.status)
                && run.chat_session_id.as_deref() == Some(turn.session_id.as_str())
        });
        let prompt = context(&store, &session, &turn, &runs)?;
        (prompt, check_in)
    };
    let mut replies = Vec::new();
    if !turn.reply.is_empty() {
        if let Some(harness) = crate::local::harness::chat_harness(&turn.harness)
            .filter(|harness| harness.runs_without_tools())
        {
            replies = ask_agent(harness.as_ref(), &turn, &prompt).await?;
        }
    }
    let check_in = check_in && replies.is_empty();
    Ok(
        (check_in || !replies.is_empty()).then_some(ReplySuggestions {
            message_id: turn.message_id,
            replies,
            check_in,
        }),
    )
}

async fn ask_agent(
    harness: &dyn Harness,
    turn: &FinishedTurn,
    prompt: &str,
) -> Result<Vec<String>> {
    let model = if harness.id() == "opencode" {
        match turn
            .model
            .as_deref()
            .filter(|model| !model.trim().is_empty())
        {
            Some(model) => Some(model),
            None => return Ok(Vec::new()),
        }
    } else {
        None
    };
    let reply = harness
        .one_shot_without_tools(OneShot {
            profile: turn.profile.as_deref(),
            system: SYSTEM,
            prompt,
            quality: OneShotQuality::Cheap,
            model,
            timeout: TIMEOUT,
        })
        .await?;
    Ok(parse_replies(&reply.text))
}

fn parse_replies(raw: &str) -> Vec<String> {
    let (Some(start), Some(end)) = (raw.find('{'), raw.rfind('}')) else {
        return Vec::new();
    };
    let Ok(answer) = serde_json::from_str::<Value>(raw.get(start..=end).unwrap_or_default()) else {
        return Vec::new();
    };
    let mut replies: Vec<String> = Vec::new();
    for text in answer["suggestions"].as_array().into_iter().flatten() {
        let Some(text) = text.as_str() else { continue };
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty()
            || text.chars().count() > MAX_REPLY_CHARS
            || replies.iter().any(|seen| seen.eq_ignore_ascii_case(&text))
        {
            continue;
        }
        replies.push(text);
        if replies.len() == MAX_REPLIES {
            break;
        }
    }
    replies
}

fn context(
    store: &Store,
    session: &crate::store::StoredChatSession,
    turn: &FinishedTurn,
    runs: &[crate::store::StoredRun],
) -> Result<String> {
    let project = store
        .get_local_project(&session.project_id)?
        .map(|project| project.name)
        .unwrap_or_default();
    let mut run_lines = Vec::new();
    for run in runs.iter().take(RUNS_SHOWN) {
        let experiment = store.get_local_experiment(&run.experiment_id)?;
        let name = experiment
            .as_ref()
            .map(|e| e.title.clone().unwrap_or_else(|| e.slug.clone()))
            .unwrap_or_default();
        let status = if is_terminal_status(&run.status) {
            run.status.as_str()
        } else {
            "running"
        };
        let mine = if run.chat_session_id.as_deref() == Some(session.id.as_str()) {
            " [this chat]"
        } else {
            ""
        };
        let result = run
            .result_markdown
            .as_deref()
            .map(|r| format!(" — {}", one_line(r, 300)))
            .unwrap_or_default();
        run_lines.push(format!("- {name}: {status}{mine}{result}"));
    }
    let earlier = earlier_messages(&store.list_chat_messages(&session.id)?, &turn.message_id);
    let mut voice: Vec<String> = store
        .recent_user_message_parts(&session.id, VOICE_MESSAGES * 4)?
        .iter()
        .map(|parts| message_text(parts))
        .filter(|text| !text.is_empty() && text.chars().count() <= VOICE_MAX_CHARS)
        .take(VOICE_MESSAGES)
        .collect();
    voice.reverse();
    let section = |lines: &[String]| {
        if lines.is_empty() {
            "(none)".to_string()
        } else {
            lines.join("\n")
        }
    };
    Ok(format!(
        "Project: {project}\nChat: {title}\n\n\
         Recent runs in this project (newest first):\n{runs}\n\n\
         Earlier in the chat:\n{earlier}\n\n\
         This researcher's recent messages in other chats (for their voice and habits):\n{voice}\n\n\
         AGENT'S LATEST REPLY (the turn just ended):\n{reply}",
        title = session.title.as_deref().unwrap_or_default(),
        runs = section(&run_lines),
        earlier = section(&earlier),
        voice = section(&voice.iter().map(|t| format!("- {t}")).collect::<Vec<_>>()),
        reply = tail_chars(&turn.reply, REPLY_TAIL_CHARS),
    ))
}

fn earlier_messages(messages: &[StoredChatMessage], latest: &str) -> Vec<String> {
    let by_id: HashMap<&str, &StoredChatMessage> =
        messages.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut out = Vec::new();
    let mut parent = by_id.get(latest).and_then(|m| m.parent_id.as_deref());
    while let Some(message) = parent.and_then(|id| by_id.get(id)) {
        let text = message_text(&message.parts_json);
        if !text.is_empty() && message.role != "system" {
            let who = if message.role == "user" {
                "USER"
            } else {
                "AGENT"
            };
            out.push(format!("{who}: {}", head_chars(&text, EARLIER_CHARS)));
            if out.len() == EARLIER_MESSAGES {
                break;
            }
        }
        parent = message.parent_id.as_deref();
    }
    out.reverse();
    out
}

fn message_text(parts_json: &str) -> String {
    let parts: Vec<WirePart> = serde_json::from_str(parts_json).unwrap_or_default();
    parts_text(&parts)
}

pub(super) fn parts_text(parts: &[WirePart]) -> String {
    parts
        .iter()
        .filter(|part| part.kind == "text")
        .filter_map(|part| part.text.as_deref())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn one_line(text: &str, max: usize) -> String {
    head_chars(&text.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

fn head_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn tail_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(max)).collect()
}
