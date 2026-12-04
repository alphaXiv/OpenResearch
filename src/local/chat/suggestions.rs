use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use super::{delegation, stored_to_wire, ChatHost, WireMessage, WirePart};
use crate::error::Result;
use crate::local::harness::{one_line, Harness, OneShot, OneShotQuality};
use crate::local::share::find_secret;
use crate::store::{is_terminal_status, Store, StoredChatMessage, StoredChatSession, StoredRun};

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

pub(super) struct FinishedTurn {
    pub(super) session_id: String,
    pub(super) message_id: String,
    pub(super) reply: String,
    pub(super) harness: String,
    pub(super) model: Option<String>,
    pub(super) profile: Option<String>,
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
            if host.is_busy(&session_id).await {
                return;
            }
            let suggestions = match suggest(&turn).await {
                Ok(Some(suggestions)) => suggestions,
                Ok(None) => return,
                Err(error) => {
                    eprintln!("orx up: reply suggestions for chat {session_id}: {error:#}");
                    return;
                }
            };
            let turns = host.turns.lock().await;
            if turns.contains_key(&session_id)
                || host.deleting_sessions.lock().unwrap().contains(&session_id)
            {
                return;
            }
            match Store::open().and_then(|store| store.list_chat_messages(&session_id)) {
                Ok(messages)
                    if messages.last().map(|m| m.id.as_str()) == Some(turn.message_id.as_str()) => {
                }
                Ok(_) => return,
                Err(error) => {
                    eprintln!("orx up: reply suggestions for chat {session_id}: {error:#}");
                    return;
                }
            }
            host.suggested
                .lock()
                .unwrap()
                .insert(session_id.clone(), suggestions.clone());
            host.emit_suggestions(&session_id, Some(&suggestions));
            drop(turns);
        });
    }
}

async fn suggest(turn: &FinishedTurn) -> Result<Option<ReplySuggestions>> {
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
        let check_in = store
            .chat_active_runs()?
            .iter()
            .any(|(chat, _)| *chat == turn.session_id);
        (context(&store, &session, turn)?, check_in)
    };
    let harness = crate::local::harness::chat_harness(&turn.harness)
        .filter(|harness| harness.runs_without_tools());
    let answer = match (harness, prompt) {
        (Some(harness), Some(prompt)) => match ask_agent(harness.as_ref(), turn, &prompt).await {
            Ok(answer) => answer,
            Err(error) => {
                eprintln!(
                    "orx up: reply suggestions for chat {}: {error:#}",
                    turn.session_id
                );
                None
            }
        },
        _ => None,
    };
    let check_in = check_in && answer.is_none();
    let replies = answer.unwrap_or_default();
    Ok((check_in || !replies.is_empty()).then(|| ReplySuggestions {
        message_id: turn.message_id.clone(),
        replies,
        check_in,
    }))
}

async fn ask_agent(
    harness: &dyn Harness,
    turn: &FinishedTurn,
    prompt: &str,
) -> Result<Option<Vec<String>>> {
    let model = if harness.id() == "opencode" {
        let Some(model) = turn
            .model
            .as_deref()
            .filter(|model| !model.trim().is_empty())
        else {
            return Ok(None);
        };
        Some(model)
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
    let replies = parse_replies(&reply.text);
    if replies.is_none() {
        eprintln!(
            "orx up: reply suggestions for chat {}: the model answered without a suggestions list: {}",
            turn.session_id,
            one_line(&reply.text, 300)
        );
    }
    Ok(replies)
}

fn parse_replies(raw: &str) -> Option<Vec<String>> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    let answer = serde_json::from_str::<Value>(raw.get(start..=end)?).ok()?;
    let mut replies: Vec<String> = Vec::new();
    for text in answer["suggestions"].as_array()? {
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
    Some(replies)
}

fn context(
    store: &Store,
    session: &StoredChatSession,
    turn: &FinishedTurn,
) -> Result<Option<String>> {
    if turn.reply.is_empty() || find_secret(&turn.reply).is_some() {
        return Ok(None);
    }
    let project = store
        .get_local_project(&session.project_id)?
        .map(|project| project.name)
        .unwrap_or_default();
    let runs = store.list_runs_by_project(&session.project_id)?;
    let mut run_lines = Vec::new();
    for run in runs.iter().take(RUNS_SHOWN) {
        run_lines.push(run_line(store, session, run)?);
    }
    let earlier = earlier_messages(&store.list_chat_messages(&session.id)?, &turn.message_id);
    let mut voice: Vec<String> = store
        .recent_user_message_parts(
            &session.id,
            &turn.harness,
            turn.profile.as_deref(),
            VOICE_MESSAGES * 4,
        )?
        .iter()
        .map(|parts_json| {
            let parts: Vec<WirePart> = serde_json::from_str(parts_json).unwrap_or_default();
            researcher_text(&parts)
        })
        .filter(|text| {
            !text.is_empty()
                && text.chars().count() <= VOICE_MAX_CHARS
                && find_secret(text).is_none()
        })
        .take(VOICE_MESSAGES)
        .map(|text| format!("- {text}"))
        .collect();
    voice.reverse();
    let section = |lines: &[String]| {
        if lines.is_empty() {
            "(none)".to_string()
        } else {
            lines.join("\n")
        }
    };
    let reply_chars = turn.reply.chars().count();
    Ok(Some(format!(
        "Project: {project}\nChat: {title}\n\n\
         Recent runs in this project (newest first):\n{runs}\n\n\
         Earlier in the chat:\n{earlier}\n\n\
         This researcher's recent messages in other chats (for their voice and habits):\n{voice}\n\n\
         AGENT'S LATEST REPLY (the turn just ended):\n{reply}",
        title = session.title.as_deref().unwrap_or_default(),
        runs = section(&run_lines),
        earlier = section(&earlier),
        voice = section(&voice),
        reply = turn
            .reply
            .chars()
            .skip(reply_chars.saturating_sub(REPLY_TAIL_CHARS))
            .collect::<String>(),
    )))
}

fn run_line(store: &Store, session: &StoredChatSession, run: &StoredRun) -> Result<String> {
    let name = store
        .get_local_experiment(&run.experiment_id)?
        .map(|e| e.title.unwrap_or(e.slug))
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
        .filter(|result| find_secret(result).is_none())
        .map(|result| format!(" — {}", one_line(result, 300)))
        .unwrap_or_default();
    Ok(format!("- {name}: {status}{mine}{result}"))
}

fn earlier_messages(messages: &[StoredChatMessage], latest: &str) -> Vec<String> {
    let by_id: HashMap<&str, &StoredChatMessage> =
        messages.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut out = Vec::new();
    let mut parent = by_id.get(latest).and_then(|m| m.parent_id.as_deref());
    while let Some(message) = parent.and_then(|id| by_id.get(id)) {
        if let Some((who, text)) = speaker_text(&stored_to_wire(message)) {
            if find_secret(&text).is_none() {
                out.push(format!(
                    "{who}: {}",
                    text.chars().take(EARLIER_CHARS).collect::<String>()
                ));
                if out.len() == EARLIER_MESSAGES {
                    break;
                }
            }
        }
        parent = message.parent_id.as_deref();
    }
    out.reverse();
    out
}

fn speaker_text(message: &WireMessage) -> Option<(&'static str, String)> {
    let (who, text) = match message.role.as_str() {
        "assistant" => ("AGENT", delegation::wire_text(message)),
        "user" => match researcher_text(&message.parts) {
            text if !text.is_empty() => ("USER", text),
            _ => ("ORX", delegation::wire_text(message)),
        },
        _ => return None,
    };
    (!text.is_empty()).then_some((who, text))
}

fn researcher_text(parts: &[WirePart]) -> String {
    parts
        .iter()
        .filter(|part| part.kind == "text" && part.orx.is_none())
        .filter_map(|part| part.text.as_deref())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}
