use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::ctx::{turn_ctx_from_stored, TurnCtx};
use crate::db::StoredChatTurn;
use crate::db::TurnsDb;
use crate::restart::materialize_unfinished_turns;
use crate::sink::session_harness;
use crate::slot::{Reservation, TurnState};
use crate::{stored_to_wire, TurnEvent, Turns};
use agents::contract::Driver;
use agents::transcript::WireMessage;
use agents::Adoption;
use keep::{self, Liveness, Owner, Record};
use store::Store;
use system::error::{anyhow, bail, Result};

const ADOPT_TIMEOUT: Duration = Duration::from_secs(30);

const STOP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Resumable {
    turn_id: String,
    keep_id: String,
    offset: u64,
}

#[derive(Default)]
struct Kept {
    agents: Vec<(String, Value)>,
    commands: Vec<(String, String, Value)>,
}

enum Refusal {
    Stop(String),
    Unread(String),
}

impl Refusal {
    fn unread(what: &str, error: anyhow::Error) -> Self {
        Self::Unread(format!("{what} could not be read: {error:#}"))
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Stop(reason) | Self::Unread(reason)) = self;
        f.write_str(reason)
    }
}

fn unfinished(turn: &StoredChatTurn) -> bool {
    matches!(turn.state.as_str(), "preparing" | "retrying" | "running")
}

pub(crate) async fn adopt_kept_work(chat: &Arc<Turns>, reachable: bool) -> Result<()> {
    let mut kept: BTreeMap<(String, String), Kept> = BTreeMap::new();
    let mut strays = Vec::new();
    for entry in keep::entries()? {
        match (entry.owner, entry.liveness) {
            (Record::Known(Owner::Terminal { .. }), _) => {}
            (_, Liveness::Dead) => {
                if let Err(error) = keep::remove(&entry.id) {
                    eprintln!("orx up: {error:#}");
                }
            }
            (Record::Unreadable, _) | (_, Liveness::Unknown) => {}
            (
                Record::Known(Owner::Agent {
                    harness,
                    session_id,
                    state,
                }),
                Liveness::Alive,
            ) => kept
                .entry((harness, session_id))
                .or_default()
                .agents
                .push((entry.id, state)),
            (
                Record::Known(Owner::AgentCommand {
                    harness,
                    session_id,
                    command_id,
                    state,
                }),
                Liveness::Alive,
            ) => kept
                .entry((harness, session_id))
                .or_default()
                .commands
                .push((entry.id, command_id, state)),
            (Record::Known(Owner::Unknown) | Record::Missing, Liveness::Alive) => {
                strays.push(entry.id)
            }
        }
    }
    let strays = strays.into_iter().map(|id| {
        stop(
            id,
            "child whose owner this version of orx does not know".into(),
        )
    });
    let adoptions = kept
        .into_iter()
        .map(|((harness, session_id), kept)| adopt(chat, harness, session_id, kept, reachable));
    futures::future::join(
        futures::future::join_all(strays),
        futures::future::join_all(adoptions),
    )
    .await;

    resume_turns(chat, true).await.map(drop)
}

async fn adopt(
    chat: &Arc<Turns>,
    harness_id: String,
    session_id: String,
    kept: Kept,
    reachable: bool,
) {
    let keepers: Vec<&str> = kept.agents.iter().map(|(id, _)| id.as_str()).collect();
    let claimed = if reachable {
        claim(chat, &harness_id, &session_id, &keepers)
    } else {
        Err(Refusal::Stop(
            "this server lacks the port or bearer its environment names".into(),
        ))
    };
    let (harness, resume) = match claimed {
        Ok(claimed) => claimed,
        Err(Refusal::Unread(reason)) => {
            eprintln!(
                "orx up: leaving the {harness_id} agent of chat {session_id} running: {reason}"
            );
            return;
        }
        Err(Refusal::Stop(reason)) => {
            let ids = kept
                .agents
                .into_iter()
                .map(|(id, _)| id)
                .chain(kept.commands.into_iter().map(|(id, ..)| id));
            let reason = format!("{harness_id} agent of chat {session_id}: {reason}");
            futures::future::join_all(ids.map(|id| stop(id, reason.clone()))).await;
            return;
        }
    };

    let mut commands = Some(kept.commands);
    for (keep_id, state) in kept.agents {
        let resume_at = resume
            .as_ref()
            .filter(|resume| resume.keep_id == keep_id)
            .map(|resume| resume.offset);
        let adoption = Adoption {
            keep_id: keep_id.clone(),
            session_id: session_id.clone(),
            state,
            resume_at,
            commands: commands.take().unwrap_or_default(),
        };
        let command_ids: Vec<String> = adoption
            .commands
            .iter()
            .map(|(id, ..)| id.clone())
            .collect();
        let adopted = tokio::time::timeout(
            ADOPT_TIMEOUT,
            crate::sink::adopt(harness.as_ref(), chat, adoption),
        )
        .await
        .unwrap_or_else(|_| {
            Err(anyhow!(
                "it was not taken back within {} seconds",
                ADOPT_TIMEOUT.as_secs()
            ))
        });
        match adopted {
            Ok(()) => {
                if let Some(resume) = resume.clone().filter(|_| resume_at.is_some()) {
                    chat.resumable
                        .lock()
                        .unwrap()
                        .insert(session_id.clone(), resume);
                }
            }
            Err(error) => {
                let reason = format!("{harness_id} agent of chat {session_id}: {error:#}");
                let ids = std::iter::once(keep_id).chain(command_ids);
                futures::future::join_all(ids.map(|id| stop(id, reason.clone()))).await;
            }
        }
    }
    if let Some(orphans) = commands.filter(|commands| !commands.is_empty()) {
        let reason = format!("command of chat {session_id}, whose {harness_id} agent is gone");
        futures::future::join_all(orphans.into_iter().map(|(id, ..)| stop(id, reason.clone())))
            .await;
    }
}

fn claim(
    chat: &Arc<Turns>,
    harness_id: &str,
    session_id: &str,
    keepers: &[&str],
) -> std::result::Result<(Box<dyn Driver>, Option<Resumable>), Refusal> {
    let store = Store::open().map_err(|error| Refusal::unread("the store", error))?;
    let session = chat
        .owners
        .chats
        .get_chat_session(&store, session_id)
        .map_err(|error| Refusal::unread("its chat", error))?
        .ok_or_else(|| Refusal::Stop("its chat was deleted".into()))?;
    let harness_id = harness_id
        .parse::<agents::Harness>()
        .map_err(|error| Refusal::Stop(error.to_string()))?;
    if session.harness != harness_id {
        return Err(Refusal::Stop(format!(
            "the chat now runs {}",
            session.harness
        )));
    }
    let harness = session_harness(chat.owners.chats, &harness_id, session_id)
        .ok_or_else(|| Refusal::Stop(format!("no harness of this version runs {harness_id}")))?;
    let turn = Turns::latest_turn(&store, session_id)
        .map_err(|error| Refusal::unread("its turns", error))?
        .filter(unfinished);
    let Some(turn) = turn else {
        return Ok((harness, None));
    };
    if !harness.spec().caps.resume {
        return Err(Refusal::Stop(format!(
            "its running turn {} cannot resume",
            turn.id
        )));
    }
    let ctx = resumed_turn(chat, &store, &turn)?;
    let resume = ctx.resume.as_ref().expect("a restored checkpoint resumes");
    if !keepers.contains(&resume.keep_id.as_str()) {
        return Err(Refusal::Stop(format!(
            "its running turn {} resumes on keeper {}, which is gone",
            turn.id, resume.keep_id
        )));
    }
    Ok((
        harness,
        Some(Resumable {
            turn_id: turn.id,
            keep_id: resume.keep_id.clone(),
            offset: resume.offset,
        }),
    ))
}

fn resumed_turn(
    chat: &Arc<Turns>,
    store: &Store,
    turn: &StoredChatTurn,
) -> std::result::Result<TurnCtx, Refusal> {
    let checkpoint = TurnsDb(store)
        .chat_turn_checkpoint(&turn.id)
        .map_err(|error| Refusal::unread("its checkpoint", error))?
        .ok_or_else(|| Refusal::Stop(format!("turn {} has no checkpoint", turn.id)))?;
    let session = chat
        .owners
        .chats
        .get_chat_session(store, &turn.session_id)
        .map_err(|error| Refusal::unread("its chat", error))?
        .ok_or_else(|| Refusal::Stop(format!("chat {} is gone", turn.session_id)))?;
    let project = ::projects::get_local_project(store, &session.project_id)
        .map_err(|error| Refusal::unread("its project", error))?
        .ok_or_else(|| Refusal::Stop(format!("project {} is gone", session.project_id)))?;
    let message = Turns::message(store, &turn.assistant_message_id)
        .map_err(|error| Refusal::unread("its transcript", error))?;
    let assistant = match message {
        Some(message) => stored_to_wire(&message),
        None => WireMessage {
            id: turn.assistant_message_id.clone(),
            role: "assistant".into(),
            parts: Vec::new(),
            created_at: turn.created_at,
            completed_at: None,
            parent_id: turn.user_message_id.clone(),
        },
    };
    let mut ctx = turn_ctx_from_stored(chat.clone(), store, &session, project, turn, assistant)
        .map_err(|error| Refusal::unread("its turn", error))?;
    ctx.restore_checkpoint(&checkpoint)
        .map_err(|error| Refusal::Stop(format!("{error:#}")))?;
    Ok(ctx)
}

pub(crate) async fn resume_turns(chat: &Arc<Turns>, startup: bool) -> Result<Vec<StoredChatTurn>> {
    let store = Store::open()?;
    let pending: Vec<(String, Resumable)> = chat
        .resumable
        .lock()
        .unwrap()
        .iter()
        .map(|(session_id, resume)| (session_id.clone(), resume.clone()))
        .collect();
    let mut claimed = Vec::new();
    for (session_id, resume) in pending {
        let Some(guard) = Reservation::claim(chat, &session_id, None).await else {
            continue;
        };
        chat.resumable.lock().unwrap().remove(&session_id);
        match resumed(chat, &store, &session_id, &resume) {
            Ok(ctx) => claimed.push((ctx, guard)),
            Err(error) => {
                let reason = format!(
                    "agent of chat {session_id}, whose turn {} cannot resume: {error:#}",
                    resume.turn_id
                );
                stop(resume.keep_id.clone(), reason).await;
                guard.defuse();
                chat.slots.lock().await.remove(&session_id);
                chat.release_durable_turn(&session_id);
            }
        }
    }

    let unfinished = if startup {
        if let Err(error) = TurnsDb(&store).reattach_root_recovery_cards() {
            eprintln!("orx up: chats whose history a recovery card hides stay hidden: {error:#}");
        }
        TurnsDb(&store).reconcile_unfinished_chat_turns(&chat.leases)?
    } else {
        TurnsDb(&store)
            .reconcile_expired_unfinished_chat_turns(&chat.leases, &chat.state().held_leases())?
    };
    let on_their_own = unfinished
        .iter()
        .filter(|turn| turn.error_kind.as_deref() == Some(crate::db::QUIT_ERROR_KIND))
        .cloned()
        .collect();
    for (session_id, message) in materialize_unfinished_turns(&store, chat.owners, unfinished)? {
        chat.emit(TurnEvent::message(&message, &session_id));
    }

    for (ctx, guard) in claimed {
        let (session_id, turn_id) = (ctx.session_id.clone(), ctx.turn_id.clone());
        if let Some(TurnState::Reserved { turn_id: reserved }) =
            chat.slots.lock().await.get_mut(&session_id)
        {
            *reserved = Some(turn_id.clone());
        }
        chat.emit(TurnEvent::ChatBusy {
            session_id: session_id.to_string(),
            busy: true,
        });
        match chat.launch_turn_ctx(ctx, guard).await {
            Ok(Some(_)) => {}
            Ok(_) => eprintln!("orx up: turn {turn_id} of chat {session_id} did not resume"),
            Err(error) => {
                eprintln!("orx up: could not resume turn {turn_id} of chat {session_id}: {error:#}")
            }
        }
    }
    Ok(on_their_own)
}

fn resumed(
    chat: &Arc<Turns>,
    store: &Store,
    session_id: &str,
    resume: &Resumable,
) -> Result<TurnCtx> {
    let turn = Turns::latest_turn(store, session_id)?
        .filter(|turn| turn.id == resume.turn_id && unfinished(turn))
        .ok_or_else(|| anyhow!("it is no longer the chat's running turn"))?;
    let ctx = resumed_turn(chat, store, &turn).map_err(|refusal| anyhow!("{refusal}"))?;
    let restored = ctx.resume.as_ref().expect("a restored checkpoint resumes");
    if restored.keep_id != resume.keep_id || restored.offset != resume.offset {
        bail!("its checkpoint moved after its agent was taken back");
    }
    Ok(ctx)
}

async fn stop(id: String, reason: String) {
    eprintln!("orx up: stopping kept child {id}, the {reason}");
    match keep::attach(&id).await {
        Ok(kept) => {
            if kept.handle().stop(STOP_TIMEOUT).await.is_none() {
                eprintln!("orx up: kept child {id} did not stop within {STOP_TIMEOUT:?}");
            }
        }
        Err(error) => eprintln!("orx up: could not stop kept child {id}: {error:#}"),
    }
}

pub(crate) async fn stop_kept(which: impl Fn(Option<&Owner>) -> bool, because: &str) {
    let entries = match keep::entries() {
        Ok(entries) => entries,
        Err(error) => return eprintln!("orx up: leaving kept children running: {error:#}"),
    };
    let stops = entries
        .into_iter()
        .filter(|entry| {
            entry.liveness == Liveness::Alive
                && match &entry.owner {
                    Record::Known(owner) => which(Some(owner)),
                    Record::Missing => which(None),
                    Record::Unreadable => false,
                }
        })
        .map(|entry| stop(entry.id, format!("child left running when {because}")));
    futures::future::join_all(stops).await;
}

pub(crate) struct Survivors {
    keepers: HashMap<String, HashSet<String>>,
    store: Option<Store>,
    chats: &'static dyn store::ChatTables,
}

impl Survivors {
    pub fn now(chats: &'static dyn store::ChatTables) -> Self {
        let mut keepers: HashMap<String, HashSet<String>> = HashMap::new();
        let entries = keep::entries().unwrap_or_else(|error| {
            eprintln!("orx up: no kept child counts as surviving a restart: {error:#}");
            Vec::new()
        });
        for entry in entries {
            if let (Liveness::Alive, Record::Known(Owner::Agent { session_id, .. })) =
                (entry.liveness, entry.owner)
            {
                keepers.entry(session_id).or_default().insert(entry.id);
            }
        }
        Self {
            keepers,
            store: Store::open().ok(),
            chats,
        }
    }

    pub fn resume(&self, session_id: &str, turn: Option<&TurnState>) -> bool {
        let (Some(keepers), Some(store)) = (self.keepers.get(session_id), &self.store) else {
            return false;
        };
        let resumes = self
            .chats
            .get_chat_session(store, session_id)
            .ok()
            .flatten()
            .and_then(|session| session_harness(self.chats, &session.harness, session_id))
            .is_some_and(|harness| harness.spec().caps.resume);
        resumes
            && match turn {
                None => true,
                Some(TurnState::Active(active)) => TurnsDb(store)
                    .chat_turn_checkpoint(&active.turn_id)
                    .ok()
                    .flatten()
                    .is_some_and(|checkpoint| keepers.contains(&checkpoint.keep_id)),
                Some(_) => false,
            }
    }
}
