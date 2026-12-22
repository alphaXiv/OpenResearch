use crate::db::ChatStore;
use std::collections::HashSet;
use std::fmt::Write;

use crate::attachments::{attachment_path, attachments_dir, stays_in_attachments_dir};
use crate::db::ChatsDb;
use crate::delegation;
use crate::forks::active_path;
use agents::transcript::WirePart;
use store::{Store, StoredChatSession};
use system::error::Result;
use turns::db::StoredChatMessage;
use turns::db::StoredChatTurn;
use turns::transcript::stored_to_wire;

pub const SWITCH_TOOL: &str = "provider_switch";
const MAX_TOKENS: usize = 24_000;

pub fn budget(context_window: Option<u64>) -> usize {
    context_window
        .map(|window| (window / 10) as usize)
        .unwrap_or(MAX_TOKENS)
        .min(MAX_TOKENS)
}

fn shorten(text: &str, bytes: usize) -> String {
    if text.len() <= bytes {
        return text.to_string();
    }
    let marker = "\n… [read this message by ref for the rest] …\n";
    if bytes < marker.len() {
        return String::new();
    }
    let retained = bytes - marker.len();
    let mut head = retained / 2;
    let mut tail = text.len() - (retained - head);
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}{marker}{}", &text[..head], &text[tail..])
}

fn tool_counts(parts: &[WirePart]) -> usize {
    parts
        .iter()
        .map(|part| usize::from(part.kind == "tool") + tool_counts(&part.children))
        .sum()
}

fn write_inputs(text: &mut String, parts: &[WirePart]) {
    for part in parts {
        let Some(value) = &part.text else {
            continue;
        };
        match part.kind.as_str() {
            "image" => {
                let _ = write!(text, "\nAttachment: {value} (read this ref for its path)");
            }
            "annotation" => {
                let _ = write!(text, "\nSelected text: {value}");
            }
            _ => {}
        }
    }
}

pub fn snapshot<'a>(
    messages: impl IntoIterator<Item = &'a StoredChatMessage>,
    bytes: usize,
) -> String {
    let messages: Vec<_> = messages.into_iter().collect();
    let users: Vec<_> = messages
        .iter()
        .enumerate()
        .flat_map(|(index, message)| {
            let wire = stored_to_wire(message);
            let reference = delegation::message_ref(&message.id);
            if message.role == "user" {
                let mut text = delegation::message_text(message);
                write_inputs(&mut text, &wire.parts);
                return vec![(
                    index,
                    format!("{reference} {}:\n", delegation::author(message)),
                    text,
                )];
            }
            wire.parts
                .iter()
                .filter(|part| part.kind == "steer")
                .map(|steer| {
                    let author = steer
                        .orx
                        .as_ref()
                        .map_or_else(|| "the user".into(), delegation::orx_author);
                    let mut text = steer.text.clone().unwrap_or_default();
                    write_inputs(&mut text, &steer.children);
                    (
                        index,
                        format!("{reference} {author}, during this turn:\n"),
                        text,
                    )
                })
                .collect()
        })
        .collect();
    let latest = messages.iter().enumerate().rev().find(|(_, message)| {
        message.role == "assistant" && !delegation::message_text(message).is_empty()
    });
    let mut entries: Vec<_> = users
        .iter()
        .map(|(index, label, text)| (*index, format!("{label}{text}\n\n")))
        .collect();
    let mut used = entries.iter().map(|(_, text)| text.len()).sum::<usize>();
    if used > bytes {
        let overhead = users
            .iter()
            .map(|(_, label, _)| label.len() + 2)
            .sum::<usize>();
        if overhead > bytes {
            let index = messages
                .iter()
                .filter(|message| message.role == "user")
                .map(|message| delegation::message_ref(&message.id))
                .collect::<Vec<_>>()
                .join(" ");
            let label = "User request refs (read each for the original words):\n";
            if label.len() + index.len() <= bytes {
                return format!("{label}{index}");
            }
            let cursor = messages
                .last()
                .map(|message| delegation::message_ref(&message.id))
                .unwrap_or_default();
            return shorten(&format!("Read the full conversation with the orx MCP tool `read {{\"before\":\"{cursor}\",\"limit\":50}}`, then keep paging backward. The user request index exceeds this handoff's budget."), bytes);
        }
        let allowance = bytes.saturating_sub(overhead) / users.len().max(1);
        entries = users
            .iter()
            .map(|(index, label, text)| {
                (*index, format!("{label}{}\n\n", shorten(text, allowance)))
            })
            .collect();
        used = entries.iter().map(|(_, text)| text.len()).sum();
    }
    if let Some((index, message)) = latest {
        let label = format!(
            "{} {} — latest answer · {} tools:\n",
            delegation::message_ref(&message.id),
            delegation::author(message),
            tool_counts(&stored_to_wire(message).parts)
        );
        let remaining = bytes.saturating_sub(used + label.len() + 2);
        if remaining > 0 {
            let answer = shorten(&delegation::message_text(message), remaining);
            let entry = format!("{label}{answer}\n\n");
            used += entry.len();
            entries.push((index, entry));
        }
    }
    for (index, message) in
        messages.iter().enumerate().rev().filter(|(_, message)| {
            message.role == "assistant" && !delegation::is_prompt_card(message)
        })
    {
        if latest.is_some_and(|(_, latest)| latest.id == message.id) {
            continue;
        }
        let parts = stored_to_wire(message).parts;
        let change = parts
            .iter()
            .find(|part| part.tool.as_deref() == Some(SWITCH_TOOL))
            .and_then(|part| part.state.as_ref()?.input.as_ref());
        let mut text = delegation::message_text(message);
        if let Some(change) = change {
            text = format!(
                "Agent switched: {} → {}.",
                change["fromHarness"]
                    .as_str()
                    .map(str::to_string)
                    .or(message.native_harness.as_ref().map(ToString::to_string))
                    .unwrap_or_else(|| "unknown".into()),
                change["harness"].as_str().unwrap_or("unknown"),
            );
        } else if text.is_empty() {
            let error = parts
                .iter()
                .rev()
                .find_map(|part| part.state.as_ref()?.error.as_deref());
            text = match error {
                Some(error) => {
                    format!("No reply text; turn failed: {}", delegation::preview(error))
                }
                None => "No reply text recorded.".into(),
            };
        }
        let mut label = format!(
            "{} {}",
            delegation::message_ref(&message.id),
            if change.is_some() {
                "orx".into()
            } else {
                delegation::author(message)
            }
        );
        let tools = tool_counts(&parts);
        if tools > 0 && change.is_none() {
            let _ = write!(label, " · {tools} tools");
        }
        let full = format!("{label}:\n{text}\n\n");
        let line = if used + full.len() <= bytes {
            full
        } else {
            format!("{label}:\n{}\n\n", delegation::preview(&text))
        };
        if used + line.len() <= bytes {
            used += line.len();
            entries.push((index, line));
        }
    }
    entries.sort_by_key(|(index, _)| *index);
    entries.into_iter().map(|(_, text)| text).collect()
}

#[derive(Default)]
pub struct Position {
    pub since: Option<String>,
    pub context_window: Option<u64>,
    pub switched: bool,
}

pub fn position(
    session: &StoredChatSession,
    path: &[&StoredChatMessage],
    unconfirmed: &HashSet<String>,
) -> Position {
    let seen = path.iter().rposition(|message| {
        message.role == "assistant"
            && message.native_harness.as_ref().unwrap_or(&session.harness) == &session.harness
            && session.native_session_id.is_some()
            && message.result_native_session_id == session.native_session_id
            && (session.native_fork_at.is_none()
                || message.result_native_message_id == session.native_fork_at)
            && !unconfirmed.contains(&message.id)
    });
    let tail = &path[seen.map_or(0, |index| index + 1)..];
    let switched = tail.iter().any(|message| {
        message
            .native_harness
            .as_ref()
            .is_some_and(|harness| *harness != session.harness)
            || stored_to_wire(message)
                .parts
                .iter()
                .any(|part| part.tool.as_deref() == Some(SWITCH_TOOL))
    });
    let context_window = tail.iter().rev().find_map(|message| {
        stored_to_wire(message)
            .parts
            .into_iter()
            .find(|part| part.tool.as_deref() == Some(SWITCH_TOOL))
            .and_then(|part| part.state)
            .and_then(|state| state.input)
            .filter(|input| input["harness"].as_str() == Some(session.harness.to_string().as_str()))
            .and_then(|input| input["contextWindow"].as_u64())
    });
    Position {
        since: seen.map(|index| path[index].id.clone()),
        context_window,
        switched,
    }
}

pub fn position_for(store: &Store, session: &StoredChatSession) -> Result<Position> {
    let Some(leaf) = session.active_leaf_id.as_deref() else {
        return Ok(Position::default());
    };
    let messages = turns::Turns::messages(store, &session.id)?;
    let path = active_path(&messages, Some(leaf));

    Ok(position(
        session,
        &path,
        &turns::db::unconfirmed_chat_replies(store, &session.id)?,
    ))
}

pub fn context(
    owners: store::Owners,
    store: &Store,
    session: &StoredChatSession,
    prompt: Option<&str>,
    since: Option<&str>,
    context_window: Option<u64>,
) -> Result<String> {
    let messages = turns::Turns::messages(store, &session.id)?;
    let path = session
        .active_leaf_id
        .as_deref()
        .map(|leaf| active_path(&messages, Some(leaf)))
        .unwrap_or_default();
    let seen = since.and_then(|id| path.iter().position(|message| message.id == id));
    let prior = if since.is_none() {
        crate::forks::effective_bootstrap_context(store, session)?
    } else {
        None
    };
    let compacted_after = if seen.is_none() && prior.is_some() {
        path.iter()
            .rposition(|message| turns::transcript::is_reseeded_compaction(message))
    } else {
        None
    };
    let start = seen.or(compacted_after).map_or(0, |index| index + 1);
    let selected: Vec<_> = path[start..]
        .iter()
        .copied()
        .filter(|message| message.role != "user" || Some(message.id.as_str()) != prompt)
        .collect();
    if selected.is_empty() && prior.is_none() {
        return Ok(String::new());
    }
    let mut state = format!("Chat: `{}`\n", session.id);
    if let Some(project) = ::projects::get_local_project(store, &session.project_id)? {
        let checkout = projects::checkout(
            store,
            owners,
            &project,
            Some(&session.id),
            projects::Create::No,
        )?;
        if checkout.kind == projects::CheckoutKind::Worktree {
            let cwd = projects::git::Repo::open(checkout.root);
            let _ = writeln!(state, "Worktree: {}", cwd.path().display());
            let branch = cwd.current_branch();
            let _ = writeln!(state, "Branch: {}", branch.as_deref().unwrap_or("detached"));
            if let Ok(files) = cwd.changed_files("HEAD") {
                let _ = writeln!(
                    state,
                    "Uncommitted files: {}",
                    files
                        .iter()
                        .take(15)
                        .map(|file| file.path.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            if let Ok(commits) = cwd.commits(None, "HEAD", 15) {
                for commit in commits
                    .iter()
                    .filter(|commit| commit.committed_at * 1000 >= session.created_at)
                {
                    let _ = writeln!(state, "Commit: {} {}", commit.sha, commit.subject);
                }
            }
        }
    }
    for run in runs::Runs::find(store, runs::Find::Project(&session.project_id))?
        .iter()
        .filter(|run| run.chat_session_id.as_deref() == Some(&session.id))
        .take(15)
    {
        let _ = writeln!(state, "Run: {} {}", run.id, run.status);
    }
    for child in ChatsDb(store).chat_delegates_of(&session.id)? {
        let _ = writeln!(state, "Delegate: {child}");
    }
    for queued in ChatsDb(store).list_queued_chat_messages_for_session(&session.id)? {
        let _ = writeln!(state, "Queued message: {}", queued.id);
    }
    if let Some(prompt) = delegation::pending_prompt(store, &session.id)? {
        if let Some(message) = path.iter().find(|message| {
            stored_to_wire(message)
                .parts
                .iter()
                .any(|part| part.id == prompt.id)
        }) {
            let _ = writeln!(
                state,
                "Unresolved {}: read {}",
                prompt.kind(),
                delegation::message_ref(&message.id)
            );
        }
    }
    if let Some(goal) = &session.goal {
        let _ = writeln!(state, "Goal: {goal}");
    }
    if let Some(prior) = prior {
        let _ = writeln!(state, "Earlier saved context:\n{prior}");
    }
    let state = shorten(&state, budget(context_window) / 3);
    let cli_read = r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read","arguments":{"ref":"msg_…"}}}' | orx mcp"#;
    let header = format!(
        "<orx-handoff>\n\
         You are the {} agent, continuing the user's conversation in the same worktree. \
         Earlier assistant replies name the agent that wrote them; an agent switch \
         changes who is answering, not the conversation. Use the messages below to \
         answer the current user message after this block. Prior tool actions \
         already happened. Read history only for details missing below: \
         `read {{\"ref\":\"msg_…\"}}` returns that message and its tools; \
         `read {{\"before\":\"msg_…\"}}` returns older messages, excluding that message.\n\
         If no orx MCP tool is exposed, run `{cli_read}` in this chat's shell, \
         replacing the ref. The same arguments support paging.\n\n{}\
         State now:\n{state}\nConversation (oldest first):\n",
        session.harness,
        if let Some(index) = seen {
            let message = path[index];
            format!(
                "Your native session already contains the conversation through {}, your last reply as {}. \
                 The assistant replies in that native session are yours; this is what happened since.\n\n\
                 Your last reply, already seen ({}):\n> {}\n\n",
                delegation::message_ref(&message.id),
                session.harness,
                session.harness,
                delegation::preview(&delegation::message_text(message)),
            )
        } else {
            String::new()
        }
    );
    let footer = "</orx-handoff>";
    let transcript = snapshot(
        selected,
        budget(context_window).saturating_sub(header.len() + footer.len()),
    );
    Ok(shorten(
        &format!("{header}{transcript}{footer}"),
        budget(context_window),
    ))
}

pub fn turn_text(
    owners: store::Owners,
    store: &Store,
    session: &StoredChatSession,
    turn: &StoredChatTurn,
) -> Result<String> {
    let mut text = rebase_prepared_attachment_paths(&turn.prepared_input);
    if let Some(flags) = &turn.flag_input {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(flags);
    }
    let position = position_for(store, session)?;
    if position.switched || position.since.is_none() || session.native_fork_at.is_some() {
        let prompt = turn
            .user_message_id
            .as_deref()
            .or(session.active_leaf_id.as_deref());
        let context = context(
            owners,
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

    Ok(text)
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

pub fn recovery_snapshot(
    owners: store::Owners,
    session_id: &str,
    current_turn_id: &str,
) -> Result<String> {
    let store = Store::open()?;
    let session = store
        .get_chat_session(session_id)?
        .ok_or_else(|| system::error::anyhow!("chat session not found"))?;
    let current_user_id = turns::db::get_chat_turn(&store, session_id, current_turn_id)?
        .and_then(|turn| turn.user_message_id);
    let window = session
        .context_usage_json
        .as_ref()
        .and_then(|usage| usage["contextWindow"].as_u64());
    context(
        owners,
        &store,
        &session,
        current_user_id.as_deref(),
        None,
        window,
    )
}
