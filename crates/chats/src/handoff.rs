use crate::db::ChatStore;
use std::fmt::Write;

use crate::attachments::{attachment_path, attachments_dir, stays_in_attachments_dir};
use crate::db::ChatsDb;
use crate::delegation;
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

fn minimum_request_bytes(id: &str) -> usize {
    id.len().min(delegation::REF_LEN) + " :\n\n\n".len()
}

pub fn branch_snapshot(store: &Store, parent: &str, leaf: &str) -> Result<String> {
    let bytes = budget(None);
    let read = store.begin_read()?;
    let mut minimum = 0;
    let mut index_bytes = 0;
    let path = turns::db::branch_metadata_until(store, parent, leaf, |row| {
        if row.role != "user" {
            return false;
        }
        minimum += minimum_request_bytes(&row.id);
        index_bytes += row.id.len().min(delegation::REF_LEN) + 1;
        index_bytes - 1 > bytes
    })?;
    if path.is_empty() {
        return Err(system::error::anyhow!(
            "side chat parent context is unavailable"
        ));
    }
    if minimum > bytes {
        read.commit()?;
        let users = path
            .iter()
            .filter(|row| row.role == "user")
            .map(|row| row.id.as_str());
        return Ok(request_index(users, leaf, bytes));
    }
    let messages = turns::db::load_branch_messages(store, parent, &path)?;
    read.commit()?;
    Ok(snapshot(&messages, bytes))
}

fn request_index<'a>(users: impl Iterator<Item = &'a str>, leaf: &str, bytes: usize) -> String {
    let index = users
        .map(delegation::message_ref)
        .collect::<Vec<_>>()
        .join(" ");
    let label = "User request refs (read each for the original words):\n";
    if label.len() + index.len() <= bytes {
        return format!("{label}{index}");
    }
    let cursor = delegation::message_ref(leaf);
    shorten(&format!("Read the full conversation with the orx MCP tool `read {{\"before\":\"{cursor}\",\"limit\":50}}`, then keep paging backward. The user request index exceeds this handoff's budget."), bytes)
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
                let mut text = delegation::text_from_parts(message, &wire.parts);
                write_inputs(&mut text, &wire.parts);
                return vec![(
                    index,
                    format!(
                        "{reference} {}:\n",
                        delegation::author_from_parts(message, &wire.parts)
                    ),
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
    let overhead = users
        .iter()
        .map(|(_, label, _)| label.len() + 2)
        .sum::<usize>();
    if overhead > bytes {
        return request_index(
            messages
                .iter()
                .filter(|message| message.role == "user")
                .map(|message| message.id.as_str()),
            messages.last().map_or("", |message| message.id.as_str()),
            bytes,
        );
    }
    let remaining = bytes - overhead;
    let truncate = users.iter().map(|(_, _, text)| text.len()).sum::<usize>() > remaining;
    let allowance = remaining / users.len().max(1);
    let mut entries: Vec<_> = users
        .into_iter()
        .map(|(index, label, text)| {
            let text = if truncate && text.len() > allowance {
                shorten(&text, allowance)
            } else {
                text
            };
            (index, format!("{label}{text}\n\n"))
        })
        .collect();
    let mut used = entries.iter().map(|(_, text)| text.len()).sum::<usize>();
    let latest = messages
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, message)| {
            if message.role != "assistant" {
                return None;
            }
            let parts = stored_to_wire(message).parts;
            let text = delegation::text_from_parts(message, &parts);
            (!text.is_empty()).then_some((index, message, parts, text))
        });
    let latest_id = latest.as_ref().map(|(_, message, _, _)| &message.id);
    if let Some((index, message, parts, text)) = latest {
        let label = format!(
            "{} {} — latest answer · {} tools:\n",
            delegation::message_ref(&message.id),
            delegation::author_from_parts(message, &parts),
            tool_counts(&parts)
        );
        let remaining = bytes.saturating_sub(used + label.len() + 2);
        if remaining > 0 {
            let answer = shorten(&text, remaining);
            let entry = format!("{label}{answer}\n\n");
            used += entry.len();
            entries.push((index, entry));
        }
    }
    for (index, message) in messages
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, message)| message.role == "assistant")
    {
        if latest_id == Some(&message.id) {
            continue;
        }
        let parts = stored_to_wire(message).parts;
        let change = parts
            .iter()
            .find(|part| part.tool.as_deref() == Some(SWITCH_TOOL))
            .and_then(|part| part.state.as_ref()?.input.as_ref());
        let mut text = delegation::text_from_parts(message, &parts);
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
                delegation::author_from_parts(message, &parts)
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
struct Position {
    since: Option<String>,
    context_window: Option<u64>,
    switched: bool,
}

enum Scan {
    Switch,
    Position,
}

pub fn switched(store: &Store, session: &StoredChatSession) -> Result<bool> {
    Ok(position_for(store, session, Scan::Switch)?.switched)
}

fn position_for(store: &Store, session: &StoredChatSession, scan: Scan) -> Result<Position> {
    let Some(leaf) = session.active_leaf_id.as_deref() else {
        return Ok(Position::default());
    };
    let snapshot = store.begin_read()?;
    let mut first_reply = true;
    let mut unconfirmed = None;
    let mut position = Position::default();
    turns::db::visit_branch_until(
        store,
        &session.id,
        leaf,
        Some(SWITCH_TOOL),
        |message, possible| {
            let foreign = message
                .native_harness
                .as_ref()
                .is_some_and(|harness| *harness != session.harness);
            if message.role == "assistant"
                && !foreign
                && session.native_session_id.is_some()
                && message.result_native_session_id == session.native_session_id
                && (session.native_fork_at.is_none()
                    || message.result_native_message_id == session.native_fork_at)
            {
                let replies = if first_reply {
                    first_reply = false;
                    &turns::db::unconfirmed_chat_replies(store, &session.id, Some(&message.id))?
                } else {
                    match &unconfirmed {
                        Some(replies) => replies,
                        None => unconfirmed.insert(turns::db::unconfirmed_chat_replies(
                            store,
                            &session.id,
                            None,
                        )?),
                    }
                };
                if !replies.contains(&message.id) {
                    position.since = Some(message.id.clone());
                    return Ok(true);
                }
            }
            position.switched |= foreign;
            if matches!(scan, Scan::Switch) && foreign {
                return Ok(true);
            }
            if !possible || position.context_window.is_some() {
                return Ok(false);
            }
            let message = turns::Turns::message(store, &message.id)?
                .ok_or_else(|| system::error::anyhow!("chat branch message unavailable"))?;
            let Some(part) = stored_to_wire(&message)
                .parts
                .into_iter()
                .find(|part| part.tool.as_deref() == Some(SWITCH_TOOL))
            else {
                return Ok(false);
            };
            position.switched = true;
            if matches!(scan, Scan::Switch) {
                return Ok(true);
            }
            position.context_window = part
                .state
                .and_then(|state| state.input)
                .filter(|input| {
                    input["harness"].as_str() == Some(session.harness.to_string().as_str())
                })
                .and_then(|input| input["contextWindow"].as_u64());
            Ok(false)
        },
    )?;
    snapshot.commit()?;
    Ok(position)
}

struct ContextHistory {
    path: Vec<StoredChatMessage>,
    index: Option<Vec<store_sql::ChatAncestor>>,
    pending: Option<delegation::PendingPrompt>,
}

fn context_history(
    store: &Store,
    session: &StoredChatSession,
    prompt: Option<&str>,
    since: Option<&str>,
    has_prior: bool,
    bytes: usize,
) -> Result<ContextHistory> {
    let read = store.begin_read()?;
    let pending = delegation::pending_prompt(store, &session.id)?;
    let mut index = None;
    let path = if let Some(leaf) = session.active_leaf_id.as_deref() {
        let mut rows = turns::db::branch_metadata_until(store, &session.id, leaf, |row| {
            pending.is_none() && Some(row.id.as_str()) == since
        })?;
        if rows.is_empty() {
            turns::Turns::messages(store, &session.id)?
        } else {
            if pending.is_none() && !has_prior {
                let confirmed = usize::from(Some(rows[0].id.as_str()) == since);
                let tail = &rows[confirmed..];
                let minimum = tail
                    .iter()
                    .filter(|m| m.role == "user" && Some(m.id.as_str()) != prompt)
                    .map(|m| minimum_request_bytes(&m.id))
                    .sum::<usize>();
                if minimum > bytes {
                    let mut refs = rows.split_off(confirmed);
                    refs.retain(|m| m.role != "user" || Some(m.id.as_str()) != prompt);
                    index = Some(refs);
                }
            }
            turns::db::load_branch_messages(store, &session.id, &rows)?
        }
    } else {
        Vec::new()
    };
    read.commit()?;
    Ok(ContextHistory {
        path,
        index,
        pending,
    })
}

type Workspace = Option<(std::path::PathBuf, String)>;

pub async fn collect_workspace(root: std::path::PathBuf, created_at: i64) -> Result<Workspace> {
    let workspace = tokio::task::spawn_blocking(move || {
        let text = worktree_state(&root, created_at);
        (root, text)
    })
    .await?;
    Ok(Some(workspace))
}

fn worktree_state(root: &std::path::Path, created_at: i64) -> String {
    let mut state = String::new();
    let cwd = projects::git::Repo::open(root);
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
            .filter(|commit| commit.committed_at * 1000 >= created_at)
        {
            let _ = writeln!(state, "Commit: {} {}", commit.sha, commit.subject);
        }
    }
    state
}

fn context(
    workspace: &mut Workspace,
    owners: store::Owners,
    store: &Store,
    session: &StoredChatSession,
    prompt: Option<&str>,
    since: Option<&str>,
    context_window: Option<u64>,
) -> Result<String> {
    let prior = if since.is_none() {
        crate::forks::effective_bootstrap_context(store, session)?
    } else {
        None
    };
    let ContextHistory {
        path,
        index,
        pending,
    } = context_history(
        store,
        session,
        prompt,
        since,
        prior.is_some(),
        budget(context_window),
    )?;
    let seen = since.and_then(|id| path.iter().position(|message| message.id == id));
    let compacted_after = if seen.is_none() && prior.is_some() {
        path.iter()
            .rposition(turns::transcript::is_reseeded_compaction)
    } else {
        None
    };
    let start = seen.or(compacted_after).map_or(0, |index| index + 1);
    let selected: Vec<_> = path[start..]
        .iter()
        .filter(|message| message.role != "user" || Some(message.id.as_str()) != prompt)
        .collect();
    if selected.is_empty() && prior.is_none() && index.is_none() {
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
            if workspace
                .as_ref()
                .is_none_or(|(root, _)| root != &checkout.root)
            {
                let text = worktree_state(&checkout.root, session.created_at);
                *workspace = Some((checkout.root, text));
            }
            if let Some((_, text)) = workspace {
                state.push_str(text);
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
    if let Some(prompt) = pending {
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
            let message = &path[index];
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
    let bytes = budget(context_window).saturating_sub(header.len() + footer.len());
    let transcript = match index {
        Some(refs) => request_index(
            refs.iter()
                .filter(|m| m.role == "user")
                .map(|m| m.id.as_str()),
            refs.last().map_or("", |m| m.id.as_str()),
            bytes,
        ),
        None => snapshot(selected, bytes),
    };
    Ok(shorten(
        &format!("{header}{transcript}{footer}"),
        budget(context_window),
    ))
}

fn turn_context(
    workspace: &mut Workspace,
    owners: store::Owners,
    store: &Store,
    session: &StoredChatSession,
    turn: &StoredChatTurn,
) -> Result<String> {
    let position = position_for(store, session, Scan::Position)?;
    if position.switched || position.since.is_none() || session.native_fork_at.is_some() {
        let prompt = turn
            .user_message_id
            .as_deref()
            .or(session.active_leaf_id.as_deref());
        return context(
            workspace,
            owners,
            store,
            session,
            prompt,
            position.since.as_deref(),
            position.context_window,
        );
    }
    Ok(String::new())
}

pub struct PreparedContext {
    workspace: Workspace,
    version: store::ReadVersion,
    text: String,
}

pub fn prepare_context(
    owners: store::Owners,
    store: &Store,
    session: &StoredChatSession,
    turn: &StoredChatTurn,
    mut workspace: Workspace,
) -> Result<PreparedContext> {
    let read = store.begin_read()?;
    let version = store.read_version()?;
    let text = turn_context(&mut workspace, owners, store, session, turn)?;
    read.commit()?;
    Ok(PreparedContext {
        workspace,
        version,
        text,
    })
}

impl PreparedContext {
    pub fn begin_turn<'a>(
        mut self,
        owners: store::Owners,
        store: &'a Store,
        session: &StoredChatSession,
        turn: &StoredChatTurn,
    ) -> Result<(store::Transaction<'a>, String)> {
        let write = store.begin_immediate()?;
        if store.read_version()? != self.version {
            self.text = turn_context(&mut self.workspace, owners, store, session, turn)?;
        }
        Ok((write, self.text))
    }
}

pub fn turn_text(
    owners: store::Owners,
    store: &Store,
    session: &StoredChatSession,
    turn: &StoredChatTurn,
) -> Result<String> {
    let context = turn_context(&mut None, owners, store, session, turn)?;
    Ok(with_context(context, turn))
}

pub fn with_context(context: String, turn: &StoredChatTurn) -> String {
    let mut text = rebase_prepared_attachment_paths(&turn.prepared_input);
    if let Some(flags) = &turn.flag_input {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(flags);
    }
    if context.is_empty() {
        text
    } else {
        format!("{context}\n\n{text}")
    }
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
        &mut None,
        owners,
        &store,
        &session,
        current_user_id.as_deref(),
        None,
        window,
    )
}
