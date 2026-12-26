use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use agents::transcript::{OrxDisplay, OrxKind, OrxSource};
use store::Store;
use system::clock::paced;
use system::error::Result;
use system::now_ms;
use tokio::sync::broadcast;
use turns::Reserve;

use super::ORX_MESSAGE_PREFIX;
use crate::db::{ChatResearch, ChatStore, ChatsDb};
use crate::swarm::with_delegates;
use crate::{Chats, TurnSubmission};

const IDLE_WAIT: Duration = Duration::from_secs(2 * 60);

impl Chats {
    pub async fn end_all_research(&self) -> Result<()> {
        let store = Store::open()?;
        for id in ChatsDb(&store).end_all_chat_research()? {
            self.emit_session(store.get_chat_session(&id)?).await;
        }
        Ok(())
    }
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

pub(crate) async fn run_research(
    chat: Arc<Chats>,
    mut runs: broadcast::Receiver<runs::RunEvent>,
    gate: turns::LeaseGate,
) {
    let mut chats = chat.turns.subscribe();
    let mut tick = tokio::time::interval(paced(Duration::from_secs(30)));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            event = runs.recv() => match event {
                Ok(runs::RunEvent::Changed { .. } | runs::RunEvent::Notices { .. })
                | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return,
                _ => continue,
            },
            event = chats.recv() => match event {
                Ok(turns::TurnEvent::ChatBusy { busy: false, .. })
                | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return,
                _ => continue,
            },
            _ = tick.tick() => {},
        }
        if gate.moving() {
            continue;
        }
        let _guard = gate.lock().await;
        if gate.moving() {
            continue;
        }
        if let Err(error) = sweep(&chat).await {
            eprintln!("orx up: research: sweep failed: {error:#}");
        }
    }
}

async fn sweep(chat: &Arc<Chats>) -> Result<()> {
    let chats = {
        let store = Store::open()?;
        if !account::ui_state(&store)?.keep_researching {
            return Ok(());
        }
        ChatsDb(&store).researching_chats()?
    };
    let mut waiting = Waiting::now(chat).await?;
    for research in chats {
        if waiting.busy.contains(&research.session_id) {
            continue;
        }
        match consider(chat, &research, &waiting).await {
            Ok(true) => waiting = Waiting::now(chat).await?,
            Ok(false) => {}
            Err(error) => {
                eprintln!("orx up: research: chat {}: {error:#}", research.session_id)
            }
        }
    }
    Ok(())
}

struct Waiting {
    busy: HashSet<String>,
    pending: HashSet<String>,
    news: HashSet<String>,
    running: HashSet<String>,
}

impl Waiting {
    async fn now(chat: &Arc<Chats>) -> Result<Self> {
        let busy = chat.turns.busy().await.into_iter().collect();
        let store = Store::open()?;
        Ok(Self {
            busy,
            pending: runs::Runs::chats_with_pending_notices(&store)?,
            news: ChatsDb(&store)
                .list_ready_chat_subscriptions(chat.leases())?
                .into_iter()
                .map(|ready| ready.subscriber_session_id)
                .collect(),
            running: runs::Runs::chats_with_active_runs(&store)?,
        })
    }
}

fn review_due(research: &ChatResearch, waiting: &Waiting, now: i64) -> Result<bool> {
    let store = Store::open()?;
    let id = research.session_id.as_str();
    let Some(from) = research.from else {
        return Ok(false);
    };
    let family = with_delegates(&store, [id.to_string()])?;
    for chat in &family {
        if (waiting.pending.contains(chat) || waiting.news.contains(chat))
            && (chat == id || ChatsDb(&store).chat_paused_at(chat)?.is_none())
        {
            return Ok(false);
        }
    }
    let woke_at = research.woke_at.filter(|woke_at| *woke_at >= from);
    let Some(ended_at) = turns::Turns::latest_turn(&store, id)?
        .filter(|turn| turn.state == "completed")
        .map(|turn| turn.updated_at)
    else {
        return Ok(false);
    };
    let Some(session) = store.get_chat_session(id)? else {
        return Ok(false);
    };
    if ChatsDb(&store).chat_limit_timer_stopped(id)?
        || ChatsDb(&store)
            .usage_limit(
                &session.harness,
                session.profile_id.as_deref(),
                session.model.as_deref(),
            )?
            .is_some()
    {
        return Ok(false);
    }
    let side_chats = ChatsDb(&store).side_chats_of(id)?;
    if family
        .iter()
        .chain(&side_chats)
        .any(|chat| chat != id && waiting.busy.contains(chat))
    {
        return Ok(false);
    }
    if family
        .iter()
        .chain(&side_chats)
        .any(|chat| waiting.running.contains(chat))
    {
        return Ok(false);
    }
    let unsent = woke_at.is_some_and(|woke_at| woke_at > ended_at);
    let quiet = match woke_at {
        Some(woke_at) if !unsent => {
            !runs::chats_launched_run_since(&store, &family, woke_at)?
                && !runs::chats_got_result_since(&store, &family, woke_at)?
        }
        _ => false,
    };
    let wait = if unsent || quiet {
        paced(IDLE_WAIT)
    } else {
        Duration::ZERO
    };
    let since = woke_at.map_or(ended_at, |woke_at| woke_at.max(ended_at));
    Ok(now >= since.saturating_add(millis(wait)))
}

async fn consider(chat: &Arc<Chats>, research: &ChatResearch, waiting: &Waiting) -> Result<bool> {
    let id = research.session_id.as_str();
    let now = now_ms();
    if !review_due(research, waiting, now)? {
        return Ok(false);
    }
    let Some(guard) = chat
        .turns
        .reserve(
            id,
            Reserve::Idle {
                allow_queued: false,
            },
        )
        .await
    else {
        return Ok(false);
    };
    let Some(research) = ChatsDb(&Store::open()?)
        .research_chat(id)?
        .filter(|current| current.from == research.from)
    else {
        guard.release().await;
        return Ok(false);
    };
    let goal = research.goal.as_deref().unwrap_or("the user's goal");
    let sent = chat
        .send_orx_messages(
            id,
            vec![(
                format!(
                    "{ORX_MESSAGE_PREFIX}**Review your progress.** Continuous research is on for this chat. Goal: {goal}\n\n\
                     Use `delegate` with `review: true` and no `model`, `route` or `effort` to start a fresh reviewer with the brief from `orx skill experiment-runs/review`, then end your turn; its answer arrives here. If you can't delegate, review it yourself.\n\n\
                     When it answers, decide. If that drops, postpones or replaces something the user proposed, tell them plainly what changed, why, and what would bring it back. Update the goal with `orx research start` when the user's direction changes. If there is a step worth taking, take it now, without relaunching anything still running. If the runs in flight already are that step, end your turn and wait for them. If the goal is met, nothing left is worth its compute, or only the user can unblock you, run `orx research stop \"<why>\"` and end with what you found; until you do, orx keeps asking."
                ),
                OrxDisplay {
                    text: "Reviewed its progress".to_string(),
                    source: OrxSource {
                        kind: OrxKind::Other,
                        from: None,
                        status: Some("research_review".to_string()),
                        post_ids: Vec::new(),
                    },
                },
            )],
            guard,
        )
        .await;
    if matches!(sent, Ok(TurnSubmission::Started(_))) {
        account::telemetry::capture(account::telemetry::Event::ResearchReviewRequested {
            chat: id,
        });
    }
    if let Err(error) = sent {
        if let Err(record) =
            Store::open().and_then(|store| ChatsDb(&store).record_chat_research_wake(id, now))
        {
            eprintln!("orx up: research: chat {id}: failed wake not recorded: {record:#}");
        }
        return Err(error);
    }
    ChatsDb(&Store::open()?).record_chat_research_wake(id, now)?;
    Ok(true)
}
