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
use crate::Chats;

const IDLE_WAIT: Duration = Duration::from_secs(2 * 60);
const EMPTY_WAKES_BEFORE_STOP: i64 = 3;

pub(crate) fn researching(store: &Store, session_id: &str) -> Result<bool> {
    Ok(account::ui_state(store)?.keep_researching
        && ChatsDb(store).research_chat(session_id)?.is_some())
}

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

enum Plan {
    Wait,
    GiveUp(i64),
    Review { quiet_wakes: i64 },
}

fn plan(research: &ChatResearch, waiting: &Waiting, now: i64) -> Result<Plan> {
    let store = Store::open()?;
    let id = research.session_id.as_str();
    let Some(from) = research.from else {
        return Ok(Plan::Wait);
    };
    let family = with_delegates(&store, [id.to_string()])?;
    for chat in &family {
        if (waiting.pending.contains(chat) || waiting.news.contains(chat))
            && (chat == id || ChatsDb(&store).chat_paused_at(chat)?.is_none())
        {
            return Ok(Plan::Wait);
        }
    }
    let woke_at = research.woke_at.filter(|woke_at| *woke_at >= from);
    let Some(ended_at) = turns::Turns::latest_turn(&store, id)?
        .filter(|turn| {
            turn.state == "completed"
                || (turn.state == "failed"
                    && matches!(turn.delivery_state.as_str(), "not_sent" | "rejected")
                    && woke_at.is_some_and(|woke_at| turn.created_at >= woke_at))
        })
        .map(|turn| turn.updated_at)
    else {
        return Ok(Plan::Wait);
    };
    let Some(session) = store.get_chat_session(id)? else {
        return Ok(Plan::Wait);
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
        return Ok(Plan::Wait);
    }
    let side_chats = ChatsDb(&store).side_chats_of(id)?;
    let helpers = || family.iter().filter(|chat| *chat != id).chain(&side_chats);
    if helpers().any(|chat| waiting.busy.contains(chat)) {
        return Ok(Plan::Wait);
    }
    let unsent = woke_at.is_some_and(|woke_at| woke_at > ended_at);
    let quiet = match woke_at {
        Some(woke_at) if !unsent => {
            !runs::chats_launched_run_since(&store, &family, woke_at)?
                && runs::chats_results_since(&store, &family, woke_at)? == 0
        }
        _ => false,
    };
    if quiet
        && (waiting.running.contains(id) || helpers().any(|chat| waiting.running.contains(chat)))
    {
        return Ok(Plan::Wait);
    }
    let quiet_wakes = if unsent {
        research.quiet_wakes
    } else if quiet {
        research.quiet_wakes.saturating_add(1)
    } else {
        0
    };
    if quiet_wakes >= EMPTY_WAKES_BEFORE_STOP {
        return Ok(Plan::GiveUp(from));
    }
    let backoff = quiet_wakes.saturating_add(i64::from(unsent));
    let wait = match u32::try_from(backoff).unwrap_or(u32::MAX) {
        0 => Duration::ZERO,
        wakes => paced(IDLE_WAIT).saturating_mul(1u32 << (wakes - 1).min(16)),
    };
    let since = woke_at.map_or(ended_at, |woke_at| woke_at.max(ended_at));
    if now < since.saturating_add(millis(wait)) {
        return Ok(Plan::Wait);
    }
    Ok(Plan::Review { quiet_wakes })
}

async fn consider(chat: &Arc<Chats>, research: &ChatResearch, waiting: &Waiting) -> Result<bool> {
    let id = research.session_id.as_str();
    let now = now_ms();
    let quiet_wakes = match plan(research, waiting, now)? {
        Plan::Wait => return Ok(false),
        Plan::Review { quiet_wakes } => quiet_wakes,
        Plan::GiveUp(from) => {
            let session = {
                let store = Store::open()?;
                if !ChatsDb(&store).give_up_chat_research(id, from)? {
                    return Ok(false);
                }
                store.get_chat_session(id)?
            };
            chat.emit_session(session).await;
            return Ok(false);
        }
    };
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
    let last = if quiet_wakes + 1 == EMPTY_WAKES_BEFORE_STOP {
        "\n\nThis is the last review: the last ones launched nothing. If nothing here is worth launching, run `orx research stop`; unless you launch something now, orx turns research off after this turn."
    } else {
        ""
    };
    let goal = research.goal.as_deref().unwrap_or("the user's goal");
    let sent = chat
        .send_orx_messages(
            id,
            vec![(
                format!(
                    "{ORX_MESSAGE_PREFIX}**Review your progress.** Continuous research is on for this chat. Goal: {goal}\n\n\
                     Use `delegate` with `review: true` to start a fresh reviewer with the brief in `orx-experiment-tree` references/review.md, then end your turn; its answer arrives here. If you can't delegate, review it yourself.\n\n\
                     When it answers, decide. If there is a step worth taking, take it now, without relaunching anything still running. If the runs in flight already are that step, end your turn and wait for them. If the goal is met, the ideas are exhausted, or only the user can unblock you, run `orx research stop \"<why>\"` and end with what you found.{last}"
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
    if let Err(error) = sent {
        if let Err(record) = Store::open()
            .and_then(|store| ChatsDb(&store).record_chat_research_wake(id, now, quiet_wakes))
        {
            eprintln!("orx up: research: chat {id}: failed wake not recorded: {record:#}");
        }
        return Err(error);
    }
    ChatsDb(&Store::open()?).record_chat_research_wake(id, now, quiet_wakes)?;
    Ok(true)
}
