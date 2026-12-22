use crate::db::ChatStore;
use sha2::{Digest as _, Sha256};

use super::ORX_MESSAGE_PREFIX;
use crate::attachments::{attachment_path, attachments_dir};
use crate::db::ChatsDb;
use agents::models::routes::Route;
use agents::transcript::{MessagePhase, OrxKind, OrxSource, WirePart, WirePrompt};
use agents::PermissionMode;
use store::{Store, StoredChatSession};
use system::error::{anyhow, Result};
use system::now_ms;
use turns::db::StoredChatMessage;
use turns::transcript::stored_to_wire;

const ANSWER_INLINE_BYTES: usize = 16 * 1024;

const ANSWER_PREVIEW_CHARS: usize = 200;

fn permission_rank(session: &StoredChatSession) -> Option<u8> {
    let mode = agents::harness_options(&session.harness)
        .and_then(|options| options.effective_permission_id(session.permission_mode.as_deref()))
        .and_then(|id| {
            agents::harness_options(&session.harness)
                .and_then(|options| options.permission_mode(&id))
        })?;
    Some(if session.plan_mode {
        0
    } else {
        mode_rank(mode)
    })
}

fn mode_rank(mode: PermissionMode) -> u8 {
    match mode {
        PermissionMode::Plan | PermissionMode::Ask => 0,
        PermissionMode::AcceptEdits => 1,
        PermissionMode::Auto => 2,
        PermissionMode::Bypass => 3,
    }
}

pub fn delegate_permission(
    parent: &StoredChatSession,
    harness_id: &agents::Harness,
) -> Result<Option<String>> {
    let ceiling = permission_rank(parent).unwrap_or(0);
    let child = agents::require_requested(harness_id)?;
    let choices = (child.spec().options)().permission_modes;
    if choices.is_empty() {
        return if ceiling == mode_rank(PermissionMode::Bypass) {
            Ok(None)
        } else {
            Err(anyhow!(
                "{} has no permission modes orx can hold to this chat's; pick another `route`, or ask the user.",
                child.spec().name
            ))
        };
    }
    choices
        .iter()
        .filter_map(|choice| {
            PermissionMode::from_id(&choice.id)
                .filter(|mode| *mode != PermissionMode::Plan)
                .filter(|mode| child.check_mode(*mode).is_ok())
                .map(|mode| (mode_rank(mode), choice.id.clone()))
        })
        .filter(|(rank, _)| *rank <= ceiling)
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, id)| Some(id))
        .ok_or_else(|| {
            anyhow!(
                "{} has no permission mode as narrow as this chat's",
                child.spec().name
            )
        })
}

pub fn started_chat_id(parent: &StoredChatSession, request: Option<&str>) -> String {
    let uuid = match request {
        Some(request) => request_key(&parent.id, request),
        None => uuid::Uuid::new_v4(),
    };
    format!("chat_{uuid}")
}

pub fn request_key(caller: &str, request: &str) -> uuid::Uuid {
    let digest = Sha256::digest(format!("{caller}:{request}").as_bytes());
    uuid::Uuid::from_bytes(
        digest[..16]
            .try_into()
            .expect("a SHA-256 digest has 16 bytes"),
    )
}

pub fn delegate_session(
    id: String,
    parent: &StoredChatSession,
    route: Option<&Route>,
    permission_mode: Option<String>,
    effort: Option<String>,
    title: Option<String>,
    own_worktree: bool,
) -> StoredChatSession {
    let now = now_ms();
    let harness = route.map_or(&parent.harness, |route| &route.harness);
    StoredChatSession {
        profile_id: route.and_then(|route| route.profile.clone()).or_else(|| {
            (*harness == parent.harness)
                .then(|| parent.profile_id.clone())
                .flatten()
        }),
        id,
        project_id: parent.project_id.clone(),
        harness: harness.clone(),
        native_session_id: None,
        native_fork_at: None,
        title_source: title.is_some().then(|| "user".to_string()),
        title,
        model: route.map(|route| route.model.clone()),
        service_tier: None,
        permission_mode,
        plan_mode: false,
        plan_reset_pending: false,
        reasoning_level: effort,
        archived: false,
        context_usage_json: None,
        bootstrap_context: None,
        goal: None,
        active_leaf_id: None,
        side_parent_session_id: (!own_worktree).then(|| parent.id.clone()),
        side_parent_leaf_id: None,
        created_at: now,
        updated_at: now,
    }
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

pub fn answer(store: &Store, assistant_message_id: &str) -> Result<String> {
    Ok(turns::Turns::message(store, assistant_message_id)?
        .map(|message| message_text(&message))
        .unwrap_or_default())
}

const REF_HEX: usize = 8;

fn is_ref_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn is_ref_hex(text: &str) -> bool {
    text.len() == REF_HEX && text.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn is_prompt_card(message: &StoredChatMessage) -> bool {
    if message.role != "assistant" {
        return false;
    }
    let parts = stored_to_wire(message).parts;
    !parts.is_empty() && parts.iter().all(|part| part.kind == "prompt")
}

fn listed_in_transcript(message: &StoredChatMessage) -> bool {
    matches!(message.role.as_str(), "user" | "assistant") && !is_prompt_card(message)
}

pub fn message_ref(message_id: &str) -> String {
    let short = message_id
        .strip_prefix("msg_")
        .and_then(|rest| rest.get(..REF_HEX))
        .filter(|hex| is_ref_hex(hex));
    match short {
        Some(hex) => format!("msg_{hex}"),
        None => message_id.to_string(),
    }
}

pub fn expand_refs(store: &Store, text: &str) -> Result<String> {
    let mut expanded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("msg_") {
        let end = rest[start..]
            .char_indices()
            .find(|(_, c)| !is_ref_word(*c))
            .map_or(rest.len(), |(offset, _)| start + offset);
        let token = &rest[start..end];
        let cited = if rest[..start].chars().next_back().is_some_and(is_ref_word) {
            None
        } else if token.strip_prefix("msg_").is_some_and(is_ref_hex) {
            cited_message(store, token)?
        } else {
            turns::Turns::message(store, token)?
        };
        match cited {
            Some(message) => {
                let quote = quote(&message)?;
                expanded.push_str(rest[..start].trim_end());
                expanded.push_str(&quote);
                rest = rest[end..].trim_start();
            }
            None => {
                expanded.push_str(&rest[..start + 1]);
                rest = &rest[start + 1..];
            }
        }
    }
    expanded.push_str(rest);
    Ok(expanded.trim().to_string())
}

pub fn cited_message(store: &Store, cited: &str) -> Result<Option<StoredChatMessage>> {
    let Some(hex) = cited.strip_prefix("msg_") else {
        return Ok(None);
    };
    if let Some(message) = turns::Turns::message(store, cited)? {
        return Ok(Some(message));
    }
    let ids = turns::db::chat_message_ids_with_prefix(store, hex)?;
    let [id] = ids.as_slice() else {
        return Ok(None);
    };
    turns::Turns::message(store, id)
}

fn quote(message: &StoredChatMessage) -> Result<String> {
    let mut body = message_text(message);
    let images: Vec<String> = stored_to_wire(message)
        .parts
        .into_iter()
        .flat_map(|part| {
            let steered = if part.kind == "steer" {
                part.children.clone()
            } else {
                Vec::new()
            };
            std::iter::once(part).chain(steered)
        })
        .filter(|part| part.kind == "image")
        .filter_map(|part| part.text)
        .collect();
    if !images.is_empty() {
        let dir = attachments_dir()?;
        body.push_str("\n\nAttached files, saved on disk at:");
        for name in images {
            body.push_str(&format!("\n- {}", attachment_path(&dir, &name).display()));
        }
    }
    let quoted: Vec<String> = body
        .lines()
        .map(|line| {
            if line.is_empty() {
                ">".into()
            } else {
                format!("> {line}")
            }
        })
        .collect();
    Ok(format!(
        "\n\n{}\n>\n> — {}, in chat `{}` ({})\n\n",
        quoted.join("\n"),
        author(message),
        message.session_id,
        message_ref(&message.id),
    ))
}

pub fn author(message: &StoredChatMessage) -> String {
    let source = stored_to_wire(message)
        .parts
        .into_iter()
        .find_map(|part| part.orx);
    match source {
        Some(source) => orx_author(&source),
        None if message.role == "user" => "the user".into(),
        None => message
            .native_harness
            .as_ref()
            .map(|harness| format!("assistant ({harness})"))
            .unwrap_or_else(|| "assistant".into()),
    }
}

pub fn orx_author(source: &OrxSource) -> String {
    match source {
        OrxSource {
            from: Some(from),
            kind: OrxKind::Task | OrxKind::Message | OrxKind::Answer | OrxKind::Question,
            ..
        } => format!("chat `{from}`'s agent"),
        _ => "orx".into(),
    }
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
    Ok(turns::Turns::latest_replies(store, session_id)?
        .iter()
        .find_map(|message| {
            stored_to_wire(message).parts.into_iter().find_map(|part| {
                let prompt = part.prompt.filter(|prompt| !prompt.resolved)?;
                Some(PendingPrompt {
                    id: part.id,
                    prompt,
                })
            })
        }))
}

pub fn asks_agents(store: &Store, chat_id: &str, pending: &PendingPrompt) -> Result<bool> {
    Ok(pending.kind() == "question" && store.delegation(chat_id)?.parent.is_some())
}

pub(super) fn question_text(id: &str, model: &str, pending: &PendingPrompt) -> String {
    format!(
        "{ORX_MESSAGE_PREFIX}Chat `{id}` ({model}) asks a question and waits for an answer:\n\n{}\n\nAnswer with `answer` (chatId `{id}`, promptId `{}`), or ask the user.",
        question_body(&pending.prompt),
        pending.id
    )
}

pub(super) fn question_body(prompt: &WirePrompt) -> String {
    let mut lines = Vec::new();
    if let Some(header) = prompt.header.as_deref().filter(|h| !h.trim().is_empty()) {
        lines.push(format!("**{}**\n", header.trim()));
    }
    if let Some(question) = prompt.question.as_deref().filter(|q| !q.trim().is_empty()) {
        lines.push(format!("{}\n", question.trim()));
    }
    for option in &prompt.options {
        match option.description.as_deref().filter(|d| !d.is_empty()) {
            Some(description) => lines.push(format!("- {} — {description}", option.label)),
            None => lines.push(format!("- {}", option.label)),
        }
    }
    if prompt.multi_select {
        lines.push("(More than one may be chosen.)".into());
    }
    lines.join("\n").trim().to_string()
}

pub fn status(
    store: &Store,
    target: &StoredChatSession,
    working: bool,
    viewer: &str,
) -> Result<String> {
    let model = target.model.clone().unwrap_or_default();
    let pending = pending_prompt(store, &target.id)?;
    let asks_agents = match &pending {
        Some(pending) => asks_agents(store, &target.id, pending)?,
        None => false,
    };
    let turn = turns::Turns::latest_turn(store, &target.id)?;
    let mut text = match (&pending, working, &turn) {
        (Some(pending), _, _) if asks_agents => question_text(&target.id, &model, pending),
        (Some(pending), _, _) => format!(
            "Chat `{}` ({model}) waits for the user to {} in that chat.",
            target.id,
            pending.awaits()
        ),
        (None, true, _) => format!("Chat `{}` ({model}) is working.", target.id),
        (None, false, Some(turn)) => {
            let mut text = format!(
                "Chat `{}` ({model}) is idle; its latest turn {}.",
                target.id, turn.state
            );
            if let Some(error) = turn
                .error_message
                .as_deref()
                .filter(|_| turn.state != "completed")
            {
                text.push_str(&format!("\nError: {error}"));
            }
            text
        }
        (None, false, None) => format!("Chat `{}` ({model}) has not run a turn.", target.id),
    };
    let paused = ChatsDb(store)
        .list_chat_subscriptions(Some(viewer))?
        .into_iter()
        .any(|sub| sub.target_session_id == target.id && sub.paused);
    if paused {
        text.push_str(
            "\nThe user turned off its notifications to you; read it with `status` when you need it.",
        );
    }
    if let Some(turn) = turn.filter(|_| !working) {
        let answer = answer(store, &turn.assistant_message_id)?;
        if !answer.is_empty() {
            text.push_str(&format!(
                "\n\nIts answer {}:\n\n{answer}",
                message_ref(&turn.assistant_message_id),
            ));
        }
    }
    Ok(text)
}

pub fn transcript(
    store: &Store,
    session_id: &str,
    limit: usize,
    before: Option<&str>,
) -> Result<String> {
    let messages = turns::Turns::messages(store, session_id)?;
    let session = store.get_chat_session(session_id)?;
    let path = crate::forks::active_path(
        &messages,
        session
            .as_ref()
            .and_then(|session| session.active_leaf_id.as_deref()),
    );
    let end = match before {
        Some(id) => path
            .iter()
            .position(|message| message.id == id)
            .ok_or_else(|| anyhow!("The message is not on this chat's active branch."))?,
        None => path.len(),
    };
    let selected: Vec<_> = path[..end]
        .iter()
        .copied()
        .filter(|message| listed_in_transcript(message))
        .rev()
        .take(limit)
        .collect();
    let recent: Vec<String> = selected
        .iter()
        .rev()
        .map(|message| crate::handoff::snapshot([*message], 8 * 1024))
        .collect();
    if recent.is_empty() {
        return Ok(format!("Chat `{session_id}` has no messages yet."));
    }
    let mut text = recent.join("\n\n");
    if let Some(oldest) = selected.last() {
        let older = path[..end]
            .iter()
            .position(|message| message.id == oldest.id)
            .is_some_and(|index| {
                path[..index]
                    .iter()
                    .any(|message| listed_in_transcript(message))
            });
        if older {
            text.push_str(&format!(
                "\n\nOlder messages: `read {{\"before\":\"{}\",\"limit\":{limit}}}`.",
                message_ref(&oldest.id)
            ));
        }
    }
    Ok(text)
}

pub fn read_message(message: &StoredChatMessage) -> Result<String> {
    fn visible_parts(parts: Vec<WirePart>) -> Vec<WirePart> {
        parts
            .into_iter()
            .filter(|part| part.kind != "reasoning")
            .map(|mut part| {
                part.children = visible_parts(part.children);
                part
            })
            .collect()
    }

    let parts = visible_parts(stored_to_wire(message).parts);
    let mut text = format!(
        "{} {}, in chat `{}`:\n{}",
        message_ref(&message.id),
        author(message),
        message.session_id,
        serde_json::to_string(&parts)?
    );
    let has_files = parts.iter().any(|part| {
        part.kind == "image"
            || part.kind == "steer" && part.children.iter().any(|child| child.kind == "image")
    });
    if has_files {
        text.push_str(&quote(message)?);
    }
    Ok(text)
}

pub fn session_links(
    store: &Store,
    session: &StoredChatSession,
) -> Result<Option<super::DelegateLink>> {
    let delegation = store.delegation(&session.id)?;
    let Some(parent) = delegation.parent else {
        return Ok(None);
    };
    let notifies = ChatsDb(store)
        .list_chat_subscriptions(Some(&parent))?
        .into_iter()
        .any(|sub| sub.target_session_id == session.id && !sub.paused);
    let turn = turns::Turns::latest_turn(store, &session.id)?;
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
    Ok(Some(super::DelegateLink {
        parent_id: parent,
        depth: delegation.depth,
        notifies,
        state: turn.map(|turn| turn.state),
        answer,
        error,
        asking,
    }))
}

pub fn release_delegate(store: &Store, id: &str) -> Result<Option<StoredChatSession>> {
    let Some(session) = store.get_chat_session(id)? else {
        return Ok(None);
    };
    let parent = store
        .delegation(id)?
        .parent
        .ok_or_else(|| anyhow!("This chat is not a delegate."))?;
    ChatsDb(store).pause_chat_subscription(&parent, id)?;
    ChatsDb(store).remove_chat_delegate(id)?;
    Ok(Some(session))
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

pub fn delegate_task(task: &str, parent: &str, delegate: Option<(u32, bool)>) -> String {
    let Some((depth, may_delegate)) = delegate else {
        return format!(
            "{ORX_MESSAGE_PREFIX}Task from chat `{parent}`, which does not hear from you unless it subscribes; `send` it what it must know.\n\n{task}"
        );
    };
    let levels = if depth == 1 {
        "1 level".to_string()
    } else {
        format!("{depth} levels")
    };
    let nesting = if may_delegate {
        "You may start delegates of your own with `delegate`, but keep nesting shallow unless the task calls for it."
    } else {
        "You cannot start delegates of your own; do the work yourself."
    };
    format!(
        "{ORX_MESSAGE_PREFIX}Task from chat `{parent}`. You are its delegate, {levels} below a chat the user started, and your final message is your answer to it. {nesting}\n\n{task}"
    )
}

pub(super) fn inline(answer: &str, message_id: &str) -> String {
    if answer.len() <= ANSWER_INLINE_BYTES {
        return answer.to_string();
    }
    let mut end = ANSWER_INLINE_BYTES;
    while !answer.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n\n[Truncated; `read` ref {} for the full answer.]",
        &answer[..end],
        message_ref(message_id)
    )
}
