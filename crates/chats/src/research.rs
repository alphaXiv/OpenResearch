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

const REVIEW_AFTER_RESULTS: i64 = 3;
pub(crate) const REVIEWS_BEFORE_STOP: i64 = 3;
const REVIEW_EVERY: Duration = Duration::from_secs(3 * 60 * 60);
const IDLE_WAIT: Duration = Duration::from_secs(2 * 60);
const EMPTY_WAKES_BEFORE_STOP: i64 = 3;

pub(crate) enum Stop {
    NotResearching,
    TooSoon { reviews: i64 },
    Allowed,
}

pub(crate) fn may_stop(store: &Store, session_id: &str) -> Result<Stop> {
    if !account::ui_state(store)?.keep_researching
        || ChatsDb(store).research_chat(session_id)?.is_none()
    {
        return Ok(Stop::NotResearching);
    }
    let reviews = ChatsDb(store).chat_research_reviews(session_id)?;
    Ok(if reviews < REVIEWS_BEFORE_STOP {
        Stop::TooSoon { reviews }
    } else {
        Stop::Allowed
    })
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
    Wake(Wake),
}

struct Wake {
    review: bool,
    quiet_wakes: i64,
    results: i64,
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
    let reviewed_at = research.reviewed_at.unwrap_or(from);
    let results = runs::chats_results_since(&store, &family, reviewed_at)?;
    let working = family
        .iter()
        .chain(&ChatsDb(&store).side_chats_of(id)?)
        .any(|chat| waiting.running.contains(chat) || waiting.busy.contains(chat));
    let review = results >= REVIEW_AFTER_RESULTS
        || (now - reviewed_at >= millis(paced(REVIEW_EVERY)) && (results > 0 || !working));
    if !review && working {
        return Ok(Plan::Wait);
    }
    let unsent = woke_at.is_some_and(|woke_at| woke_at > ended_at);
    let quiet = match woke_at {
        Some(woke_at) if !unsent => {
            !working && !runs::chats_launched_run_since(&store, &family, woke_at)?
        }
        _ => false,
    };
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
    let review = review && !(quiet && quiet_wakes + 1 == EMPTY_WAKES_BEFORE_STOP);
    let backoff = quiet_wakes.saturating_add(i64::from(unsent));
    let wait = match u32::try_from(backoff).unwrap_or(u32::MAX) {
        0 => Duration::ZERO,
        wakes => paced(IDLE_WAIT).saturating_mul(1u32 << (wakes - 1).min(16)),
    };
    let since = woke_at.map_or(ended_at, |woke_at| woke_at.max(ended_at));
    if now < since.saturating_add(millis(wait)) {
        return Ok(Plan::Wait);
    }
    Ok(Plan::Wake(Wake {
        review,
        quiet_wakes,
        results,
    }))
}

async fn consider(chat: &Arc<Chats>, research: &ChatResearch, waiting: &Waiting) -> Result<bool> {
    let id = research.session_id.as_str();
    let now = now_ms();
    let wake = match plan(research, waiting, now)? {
        Plan::Wait => return Ok(false),
        Plan::Wake(wake) => wake,
        Plan::GiveUp(from) => {
            let session = {
                let store = Store::open()?;
                if !ChatsDb(&store).give_up_chat_research(id, now, from)? {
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
    if ChatsDb(&Store::open()?)
        .research_chat(id)?
        .is_none_or(|current| current.from != research.from)
    {
        guard.release().await;
        return Ok(false);
    }
    let Wake {
        review,
        quiet_wakes,
        results,
    } = wake;
    let last = if quiet_wakes + 1 == EMPTY_WAKES_BEFORE_STOP {
        "\n\nThis is the last nudge: the last wakes launched nothing. If nothing here is worth launching, say why in one line; orx then stops waking this chat until the user writes or resumes it."
    } else {
        ""
    };
    let (text, display) = if review {
        (
            format!(
                "{ORX_MESSAGE_PREFIX}**Direction review.** {}\n\n\
                 Load `orx-experiment-tree` and follow its references/review.md: weigh the best result against the goal and choose one move: refine this idea, pivot to an adjacent one, or raise the bar if the goal is met. Record the move with `orx milestone \"<move: why>\"`, then act on it in this turn: launch the next round or start the new direction into free capacity, and never relaunch what this chat or its delegates still have running. Research does not end on its own: never wait for permission, and stop only at the rare dead end review.md defines.",
                if results >= REVIEW_AFTER_RESULTS {
                    format!("{results} results have come in since the last review.")
                } else {
                    "A few hours have passed since the last review.".to_string()
                },
            ),
            "research_review",
        )
    } else {
        (
            format!(
                "{ORX_MESSAGE_PREFIX}**Keep researching.** Nothing you started is still running and the user has not written since your last turn.\n\n\
                 Take the most valuable next step toward the goal now: launch the next round, repair a run that answered nothing, or, if this idea is exhausted, follow `orx-experiment-tree` references/review.md and pivot to an adjacent idea. If you were waiting on the user, take the fallback you named and say so. Never end on a question about whether to continue.{last}"
            ),
            "research_continue",
        )
    };
    let sent = chat
        .send_orx_messages(
            id,
            vec![(
                text,
                OrxDisplay {
                    text: if review {
                        "Reviewed its direction"
                    } else {
                        "Kept going on its own"
                    }
                    .to_string(),
                    source: OrxSource {
                        kind: OrxKind::Other,
                        from: None,
                        status: Some(display.to_string()),
                        post_ids: Vec::new(),
                    },
                },
            )],
            guard,
        )
        .await;
    if let Err(error) = sent {
        if let Err(record) = Store::open().and_then(|store| {
            ChatsDb(&store).record_chat_research_wake(id, now, false, quiet_wakes)
        }) {
            eprintln!("orx up: research: chat {id}: failed wake not recorded: {record:#}");
        }
        return Err(error);
    }
    ChatsDb(&Store::open()?).record_chat_research_wake(id, now, review, quiet_wakes)?;
    Ok(true)
}
