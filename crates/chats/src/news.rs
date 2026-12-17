use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use system::lease::Leases;

use super::delegation::{
    answer, asks_agents, inline, message_ref, message_text, pending_prompt, question_body,
    question_text, PendingPrompt,
};
use super::ORX_MESSAGE_PREFIX;
use crate::db::ChatsDb;
use crate::db::{ReadyChatSubscription, ToldEvent};
use crate::{Chats, TurnSubmission};
use agents::transcript::{OrxDisplay, OrxKind, OrxSource};
use store::Store;
use system::error::Result;
use turns::db::TurnsDb;
use turns::transcript::stored_to_wire;
use turns::{Reservation, Reserve};

const USER_PREVIEW_CHARS: usize = 300;

pub enum News {
    Answer(ReadyChatSubscription),
    Question {
        subscriber: String,
        target: String,
        prompt: Box<PendingPrompt>,
    },
}

impl News {
    pub fn subscriber(&self) -> &str {
        match self {
            News::Answer(ready) => &ready.subscriber_session_id,
            News::Question { subscriber, .. } => subscriber,
        }
    }

    pub fn target(&self) -> &str {
        match self {
            News::Answer(ready) => &ready.target_session_id,
            News::Question { target, .. } => target,
        }
    }

    pub fn claim(&self, store: &Store, leases: &Leases) -> Result<Option<String>> {
        match self {
            News::Answer(ready) => ChatsDb(store).claim_chat_subscription(
                leases,
                self.subscriber(),
                self.target(),
                ToldEvent::Turn(&ready.turn_id),
            ),
            News::Question { prompt, .. } => ChatsDb(store).claim_chat_subscription(
                leases,
                self.subscriber(),
                self.target(),
                ToldEvent::Prompt(&prompt.id),
            ),
        }
    }

    pub fn settle(&self, store: &Store, leases: &Leases, token: &str, told: bool) -> Result<()> {
        match self {
            News::Answer(ready) => {
                let event = ToldEvent::Turn(&ready.turn_id);
                let told = told.then_some(event);
                ChatsDb(store).settle_chat_subscription(
                    leases,
                    self.subscriber(),
                    self.target(),
                    token,
                    told,
                )?;
            }
            News::Question { prompt, .. } => {
                let event = ToldEvent::Prompt(&prompt.id);
                let told = told.then_some(event);
                ChatsDb(store).settle_chat_subscription(
                    leases,
                    self.subscriber(),
                    self.target(),
                    token,
                    told,
                )?;
            }
        }
        Ok(())
    }
}

pub fn chat_news(store: &Store, leases: &Leases, subscriber: Option<&str>) -> Result<Vec<News>> {
    let mut prompts: BTreeMap<String, Option<PendingPrompt>> = BTreeMap::new();
    let mut pending = |target: &str| -> Result<Option<PendingPrompt>> {
        if !prompts.contains_key(target) {
            prompts.insert(target.to_string(), pending_prompt(store, target)?);
        }
        Ok(prompts[target].clone())
    };
    let mut news = Vec::new();
    for sub in ChatsDb(store).list_chat_subscriptions(subscriber)? {
        if sub.paused || !sub.outstanding {
            continue;
        }
        let Some(prompt) = pending(&sub.target_session_id)? else {
            continue;
        };
        if !asks_agents(store, &sub.target_session_id, &prompt)? {
            continue;
        }
        if sub.told_prompt_id.as_deref() != Some(prompt.id.as_str()) {
            news.push(News::Question {
                subscriber: sub.subscriber_session_id,
                target: sub.target_session_id,
                prompt: Box::new(prompt),
            });
        }
    }
    for ready in ChatsDb(store).list_ready_chat_subscriptions(leases)? {
        if subscriber.is_some_and(|id| id != ready.subscriber_session_id) {
            continue;
        }
        if echoes_its_subscriber(store, &ready)? {
            mark_told(
                store,
                leases,
                &ready.subscriber_session_id,
                &ready.target_session_id,
            )?;
            continue;
        }
        let asking = match pending(&ready.target_session_id)? {
            Some(prompt) => asks_agents(store, &ready.target_session_id, &prompt)?,
            None => false,
        };
        if !asking {
            news.push(News::Answer(ready));
        }
    }
    Ok(news)
}

fn echoes_its_subscriber(store: &Store, ready: &ReadyChatSubscription) -> Result<bool> {
    let Some(turn) = TurnsDb(store).get_chat_turn(&ready.target_session_id, &ready.turn_id)? else {
        return Ok(false);
    };
    let Some(message) = turn
        .user_message_id
        .map(|id| TurnsDb(store).get_chat_message(&id))
        .transpose()?
        .flatten()
    else {
        return Ok(false);
    };
    let parts = stored_to_wire(&message).parts;
    Ok(!parts.is_empty()
        && parts.iter().all(|part| {
            part.orx.as_ref().is_some_and(|orx| {
                matches!(orx.kind, OrxKind::Answer | OrxKind::Question)
                    && orx.from.as_deref() == Some(ready.subscriber_session_id.as_str())
            })
        }))
}

pub fn messages<'a>(
    store: &Store,
    news: impl IntoIterator<Item = &'a News>,
) -> Result<Vec<(String, OrxDisplay)>> {
    let mut messages = Vec::new();
    for item in news {
        let model = || -> Result<String> {
            Ok(store
                .get_chat_session(item.target())?
                .and_then(|session| session.model)
                .unwrap_or_default())
        };
        match item {
            News::Question { target, prompt, .. } => messages.push((
                question_text(target, &model()?, prompt),
                OrxDisplay {
                    text: question_body(&prompt.prompt),
                    source: source(OrxKind::Question, Some(target), None),
                },
            )),
            News::Answer(ready) => messages.push(answer_text(store, ready, &model()?)?),
        }
    }
    Ok(messages)
}

fn source(kind: OrxKind, from: Option<&str>, status: Option<&str>) -> OrxSource {
    OrxSource {
        kind,
        from: from.map(str::to_string),
        status: status.map(str::to_string),
        post_ids: Vec::new(),
    }
}

fn answer_text(
    store: &Store,
    ready: &ReadyChatSubscription,
    model: &str,
) -> Result<(String, OrxDisplay)> {
    let id = &ready.target_session_id;
    let turn = TurnsDb(store).get_chat_turn(id, &ready.turn_id)?;
    let answer = answer(store, &ready.assistant_message_id)?;
    let mut text = format!(
        "{ORX_MESSAGE_PREFIX}Chat `{id}` ({model}) finished its turn: **{}**.",
        ready.turn_state
    );
    if !answer.is_empty() {
        text.push_str(&format!(
            " Its answer is {}:\n\n{}\n",
            message_ref(&ready.assistant_message_id),
            inline(&answer, &ready.assistant_message_id)
        ));
    }
    let error = turn
        .as_ref()
        .and_then(|turn| turn.error_message.clone())
        .filter(|_| ready.turn_state != "completed");
    if let Some(error) = &error {
        text.push_str(&format!("\nError: {error}"));
    }
    let user_message = turn
        .and_then(|turn| turn.user_message_id)
        .map(|id| TurnsDb(store).get_chat_message(&id))
        .transpose()?
        .flatten();
    if let Some(message) = user_message {
        let wrote = message_text(&message);
        let from_agent = stored_to_wire(&message)
            .parts
            .iter()
            .any(|part| part.orx.is_some());
        if !from_agent && !wrote.is_empty() {
            let preview: String = wrote.chars().take(USER_PREVIEW_CHARS).collect();
            text.push_str(&format!(
                "\nThe user wrote this turn's message there {}: {preview}",
                message_ref(&message.id)
            ));
        }
    }
    let untold = ChatsDb(store).untold_chat_answers(ready)?;
    if !untold.is_empty() {
        let turns = if untold.len() == 1 { "turn" } else { "turns" };
        text.push_str(&format!(
            "\n\nBefore it, the chat finished {} more {turns} you were not told of. Their answers, oldest first:",
            untold.len()
        ));
        for id in &untold {
            let earlier = super::delegation::answer(store, id)?;
            if !earlier.is_empty() {
                text.push_str(&format!(
                    "\n\n{}:\n\n{}",
                    message_ref(id),
                    inline(&earlier, id)
                ));
            }
        }
        text.push('\n');
    }
    if let Some(pending) = pending_prompt(store, id)? {
        text.push_str(&format!(
            "\nIt waits for the user to {} in that chat.",
            pending.awaits()
        ));
    }
    let shown = OrxDisplay {
        text: if answer.is_empty() {
            error.unwrap_or_default()
        } else {
            inline(&answer, &ready.assistant_message_id)
        },
        source: source(OrxKind::Answer, Some(id), Some(&ready.turn_state)),
    };
    Ok((text.trim_end().to_string(), shown))
}

pub fn tell(store: &Store, leases: &Leases, items: Vec<News>) -> Result<Vec<String>> {
    let mut claimed = Vec::new();
    for item in items {
        if let Some(token) = item.claim(store, leases)? {
            claimed.push((item, token));
        }
    }
    let rendered = messages(store, claimed.iter().map(|(item, _)| item));
    for (item, token) in &claimed {
        item.settle(store, leases, token, rendered.is_ok())?;
    }
    Ok(rendered?.into_iter().map(|(text, _)| text).collect())
}

pub fn mark_told(store: &Store, leases: &Leases, subscriber: &str, target: &str) -> Result<()> {
    let Some(turn) = TurnsDb(store).latest_chat_turn(target)? else {
        return Ok(());
    };
    let event = ToldEvent::Turn(&turn.id);
    if let Some(token) =
        ChatsDb(store).claim_chat_subscription(leases, subscriber, target, event)?
    {
        ChatsDb(store).settle_chat_subscription(leases, subscriber, target, &token, Some(event))?;
    }
    Ok(())
}

async fn deliver_claimed_news(
    chat: &Arc<Chats>,
    session_id: &str,
    items: Vec<News>,
    guard: Reservation,
) -> Result<()> {
    let prepared: Result<_> = (|| {
        let store = Store::open()?;
        let mut claimed = Vec::new();
        for item in items {
            if let Some(token) = item.claim(&store, chat.leases())? {
                claimed.push((item, token));
            }
        }
        if claimed.is_empty() {
            return Ok(None);
        }
        match messages(&store, claimed.iter().map(|(item, _)| item)) {
            Ok(pieces) => Ok(Some((claimed, pieces))),
            Err(error) => {
                for (item, token) in &claimed {
                    item.settle(&store, chat.leases(), token, false)?;
                }
                Err(error)
            }
        }
    })();
    let (claimed, pieces) = match prepared {
        Ok(Some(ready)) => ready,
        Ok(None) => {
            guard.release().await;
            return Ok(());
        }
        Err(error) => {
            guard.release().await;
            return Err(error);
        }
    };
    let submitted = chat.send_orx_messages(session_id, pieces, guard).await;
    let told = matches!(submitted, Ok(TurnSubmission::Started(_)));
    {
        let store = Store::open()?;
        for (item, token) in &claimed {
            item.settle(&store, chat.leases(), token, told)?;
        }
    }
    if let Err(error) = submitted {
        if !chat.turns.state().occupied(session_id).await.is_some() {
            eprintln!("orx up: news for {session_id}: {error}");
        }
    }
    Ok(())
}

async fn deliver_session_news(
    chat: &Arc<Chats>,
    session_id: &str,
    guard: Reservation,
) -> Result<()> {
    let pending = {
        let store = Store::open()?;
        chat_news(&store, chat.leases(), Some(session_id))?
    };
    let mut items = Vec::new();
    for item in pending {
        if matches!(item, News::Answer(_))
            && chat.turns.state().occupied(item.target()).await.is_some()
        {
            continue;
        }
        items.push(item);
    }
    deliver_claimed_news(chat, session_id, items, guard).await
}

async fn steer_claimed_news(chat: &Arc<Chats>, session_id: &str, items: Vec<News>) -> Result<()> {
    let prepared: Result<_> = (|| {
        let store = Store::open()?;
        let mut claimed = Vec::new();
        for item in items {
            if let Some(token) = item.claim(&store, chat.leases())? {
                claimed.push((item, token));
            }
        }
        if claimed.is_empty() {
            return Ok(None);
        }
        match messages(&store, claimed.iter().map(|(item, _)| item)) {
            Ok(pieces) => Ok(Some((claimed, pieces))),
            Err(error) => {
                for (item, token) in &claimed {
                    item.settle(&store, chat.leases(), token, false)?;
                }
                Err(error)
            }
        }
    })();
    let Some((claimed, pieces)) = prepared? else {
        return Ok(());
    };
    let mut settled = Vec::with_capacity(claimed.len());
    let mut active = true;
    for ((item, token), (text, shown)) in claimed.into_iter().zip(pieces) {
        let told = if active {
            match chat.try_steer_orx(session_id, text, shown).await {
                Ok(true) => true,
                Ok(false) => {
                    active = false;
                    false
                }
                Err(error) => {
                    eprintln!("orx up: steer news for {session_id}: {error}");
                    active = false;
                    false
                }
            }
        } else {
            false
        };
        settled.push((item, token, told));
    }
    let store = Store::open()?;
    for (item, token, told) in settled {
        item.settle(&store, chat.leases(), &token, told)?;
    }
    Ok(())
}

pub async fn deliver_news(
    chat: &Arc<Chats>,
    store: Store,
    data_dir_move_in_progress: Option<&Arc<AtomicBool>>,
) -> Result<()> {
    let moving = || data_dir_move_in_progress.is_some_and(|flag| flag.load(Ordering::SeqCst));
    if moving() {
        return Ok(());
    }
    let mut by_chat: BTreeMap<String, Vec<News>> = BTreeMap::new();
    for item in chat_news(&store, chat.leases(), None)? {
        if matches!(item, News::Answer(_))
            && chat.turns.state().occupied(item.target()).await.is_some()
        {
            continue;
        }
        by_chat
            .entry(item.subscriber().to_string())
            .or_default()
            .push(item);
    }
    for (session_id, items) in by_chat {
        let Some(mut guard) = chat
            .turns
            .reserve(
                &session_id,
                Reserve::Idle {
                    allow_queued: false,
                },
            )
            .await
        else {
            if chat.turns.steering().live(&session_id).is_some() {
                let steerable: Vec<News> = items
                    .into_iter()
                    .filter(|item| !chat.is_waiting_on_news(&session_id, item.target()))
                    .collect();
                if !steerable.is_empty() && !moving() {
                    steer_claimed_news(chat, &session_id, steerable).await?;
                }
            }
            continue;
        };
        if moving() {
            guard.release().await;
            return Ok(());
        }
        if let Some(plan) = guard.plan_compaction(&store, false) {
            let session = session_id.clone();
            let moving_flag = data_dir_move_in_progress.cloned();
            let owner = chat.clone();
            match guard
                .compact_then(plan, move |guard| async move {
                    let chat = owner;
                    if moving_flag
                        .as_ref()
                        .is_some_and(|flag| flag.load(Ordering::SeqCst))
                    {
                        guard.release().await;
                        return;
                    }
                    if let Err(error) = deliver_session_news(&chat, &session, guard).await {
                        eprintln!("orx up: news for {session}: {error}");
                    }
                })
                .await
            {
                Ok(()) => continue,
                Err(returned_guard) => guard = returned_guard,
            }
        }
        deliver_claimed_news(chat, &session_id, items, guard).await?;
    }
    Ok(())
}
