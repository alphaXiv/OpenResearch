use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use agents::api::{OrxDisplay, OrxKind, OrxSource, ORX_MESSAGE_PREFIX};
use store::{ChatResearch, Store};
use system::config::paced;
use system::error::Result;
use system::now_ms;
use tokio::sync::broadcast;
use turns::slot::{TurnGuard, TurnState};

use crate::swarm::with_delegates;
use crate::ChatHost;

const REVIEW_AFTER_RESULTS: i64 = 3;
pub const REVIEWS_BEFORE_STOP: i64 = 3;
const REVIEW_EVERY: Duration = Duration::from_secs(3 * 60 * 60);
const IDLE_WAIT: Duration = Duration::from_secs(2 * 60);
const MAX_IDLE_WAIT: Duration = Duration::from_secs(4 * 60 * 60);

pub fn researching(store: &Store, session_id: &str) -> Result<bool> {
    Ok(store.ui_state()?.keep_researching && store.is_research_chat(session_id)?)
}

pub enum Stop {
    NotResearching,
    TooSoon { reviews: i64 },
    Allowed,
}

pub fn may_stop(store: &Store, session_id: &str) -> Result<Stop> {
    if !researching(store, session_id)? {
        return Ok(Stop::NotResearching);
    }
    let reviews = store.chat_research_reviews(session_id)?;
    Ok(if reviews < REVIEWS_BEFORE_STOP {
        Stop::TooSoon { reviews }
    } else {
        Stop::Allowed
    })
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(paced(duration).as_millis()).unwrap_or(i64::MAX)
}

pub async fn run_research(
    chat: Arc<ChatHost>,
    mut runs: broadcast::Receiver<runs::bus::RunEvent>,
    data_dir_move_in_progress: Arc<AtomicBool>,
    data_dir_gate: Arc<tokio::sync::Mutex<()>>,
) {
    let mut chats = chat.turns.subscribe();
    let mut tick = tokio::time::interval(paced(Duration::from_secs(30)));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            event = runs.recv() => match event {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return,
            },
            event = chats.recv() => match event {
                Ok(turns::TurnEvent::ChatBusy { busy: false, .. })
                | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return,
                _ => continue,
            },
            _ = tick.tick() => {},
        }
        if data_dir_move_in_progress.load(Ordering::SeqCst) {
            continue;
        }
        let _guard = data_dir_gate.lock().await;
        if data_dir_move_in_progress.load(Ordering::SeqCst) {
            continue;
        }
        if let Err(error) = sweep(&chat).await {
            eprintln!("orx up: research: sweep failed: {error:#}");
        }
    }
}

async fn sweep(chat: &Arc<ChatHost>) -> Result<()> {
    let (chats, pending, news) = {
        let store = Store::open()?;
        if !store.ui_state()?.keep_researching {
            return Ok(());
        }
        let pending: HashSet<String> = store.pending_run_notice_sessions()?.into_iter().collect();
        let news: HashSet<String> = store
            .list_ready_chat_subscriptions()?
            .into_iter()
            .map(|ready| ready.subscriber_session_id)
            .collect();
        (store.researching_chats()?, pending, news)
    };
    for research in chats {
        if let Err(error) = consider(chat, &research, &pending, &news).await {
            eprintln!("orx up: research: chat {}: {error:#}", research.session_id);
        }
    }
    Ok(())
}

struct Wake {
    review: bool,
    quiet: bool,
    results: i64,
}

enum Step {
    Wait,
    Wake { wake: Wake, delegates: Vec<String> },
}

fn plan(
    research: &ChatResearch,
    pending: &HashSet<String>,
    news: &HashSet<String>,
    now: i64,
) -> Result<Step> {
    let store = Store::open()?;
    let id = research.session_id.as_str();
    let Some(from) = research.from else {
        return Ok(Step::Wait);
    };
    if pending.contains(id) || news.contains(id) {
        return Ok(Step::Wait);
    }
    let Some(ended_at) = store.chat_last_turn_ended_at(id)? else {
        return Ok(Step::Wait);
    };
    let Some(session) = store.get_chat_session(id)? else {
        return Ok(Step::Wait);
    };
    if store.chat_limit_timer_stopped(id)?
        || store
            .usage_limit(
                &session.harness,
                session.profile_id.as_deref(),
                session.model.as_deref(),
            )?
            .is_some()
    {
        return Ok(Step::Wait);
    }
    let reviewed_at = research.reviewed_at.unwrap_or(from);
    let results = store.chat_results_delivered_since(id, reviewed_at)?;
    let review = results >= REVIEW_AFTER_RESULTS || now - reviewed_at >= millis(REVIEW_EVERY);
    if !review && store.chat_runs_in_flight(id)? {
        return Ok(Step::Wait);
    }
    let quiet = match research.woke_at.filter(|woke_at| *woke_at >= from) {
        Some(woke_at) if !review => !store.chat_runs_launched_since(id, woke_at)?,
        _ => false,
    };
    let wait = match u32::try_from(research.quiet_wakes).unwrap_or(u32::MAX) {
        0 => Duration::ZERO,
        quiet => paced(IDLE_WAIT)
            .saturating_mul(1u32 << (quiet - 1).min(16))
            .min(paced(MAX_IDLE_WAIT)),
    };
    if now < ended_at.saturating_add(i64::try_from(wait.as_millis()).unwrap_or(i64::MAX)) {
        return Ok(Step::Wait);
    }
    Ok(Step::Wake {
        wake: Wake {
            review,
            quiet,
            results,
        },
        delegates: with_delegates(&store, [id.to_string()])?
            .into_iter()
            .skip(1)
            .collect(),
    })
}

async fn consider(
    chat: &Arc<ChatHost>,
    research: &ChatResearch,
    pending: &HashSet<String>,
    news: &HashSet<String>,
) -> Result<()> {
    let id = research.session_id.as_str();
    if chat.turns.is_busy(id).await {
        return Ok(());
    }
    let now = now_ms();
    let Step::Wake { wake, delegates } = plan(research, pending, news, now)? else {
        return Ok(());
    };
    if !wake.review {
        for delegate in &delegates {
            if chat.turns.is_busy(delegate).await {
                return Ok(());
            }
        }
    }
    let Some(guard) = TurnGuard::claim_idle(
        &chat.turns,
        id,
        TurnState::Reserved { turn_id: None },
        false,
    )
    .await
    else {
        return Ok(());
    };
    Store::open()?.record_chat_research_wake(id, now, wake.review, wake.quiet)?;
    let Wake {
        review, results, ..
    } = wake;
    let (text, display) = if review {
        (
            format!(
                "{ORX_MESSAGE_PREFIX}**Direction review.** {}\n\n\
                 Load `orx-experiment-tree` and follow its references/review.md: weigh the best result against the goal and choose one move: refine this idea, pivot to an adjacent one, or raise the bar if the goal is met. Record the move with `orx milestone \"<move and why>\"`, then act on it in this turn: launch the next round or start the new direction. Research does not end on its own: never wait for permission, and stop only at the rare dead end review.md defines.",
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
                 Take the most valuable next step toward the goal now: launch the next round, repair a run that answered nothing, or, if this idea is exhausted, follow `orx-experiment-tree` references/review.md and pivot to an adjacent idea. If you were waiting on the user, take the fallback you named and say so. Never end on a question about whether to continue."
            ),
            "research_continue",
        )
    };
    chat.send_orx_messages(
        id,
        vec![(
            text,
            OrxDisplay {
                text: if review {
                    "Reviewing the direction"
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
    .await?;
    Ok(())
}
