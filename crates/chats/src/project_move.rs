use crate::db::ChatStore;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::ORX_MESSAGE_PREFIX;
use crate::ChatEvent;
use crate::{session_json, Chats, QueueMessageRequest};
use agents::transcript::{OrxDisplay, OrxKind, OrxSource};
use store::{LocalProject, Store};
use system::error::{anyhow, Result};
use turns::Reserve;
use turns::TurnOverrides;

pub type ProjectChangeGuard = Box<dyn Fn(&str) -> Option<Box<dyn Send>> + Send + Sync>;

use crate::db::ChatsDb;
use projects::MOVE_CANCELLED as CANCELLED;
const CHANGED: &str =
    "This chat's project changed in another window; open the chat again to try again.";
const BUSY: &str = "A chat is busy.";

fn scope(store: &Store, session_id: &str) -> Result<(LocalProject, String, Vec<String>)> {
    let session = store
        .get_chat_session(session_id)?
        .ok_or_else(|| anyhow!("Chat {session_id} was not found."))?;
    let project = ::projects::get_local_project(store, &session.project_id)?
        .ok_or_else(|| anyhow!("Project {} was not found.", session.project_id))?;
    let owner = store.chat_worktree_owner(session_id)?;
    let mut sessions = Vec::new();
    for chat in store.list_chat_sessions_by_project(&project.id)? {
        if project.is_scratch() || store.chat_worktree_owner(&chat.id)? == owner {
            sessions.push(chat.id);
        }
    }
    Ok((project, owner, sessions))
}

impl Chats {
    pub(crate) async fn move_to_new_project(
        self: &Arc<Self>,
        session_id: &str,
        name: &str,
        path: &str,
        seen: Option<(&str, bool)>,
        proposal: Option<&str>,
    ) -> Result<Option<LocalProject>> {
        let (name, _) = projects::new_project_place(name, path)?;
        let store = Store::open()?;
        let (project, _, sessions) = scope(&store, session_id)?;
        if seen.is_some_and(|seen| seen != (project.id.as_str(), project.is_scratch())) {
            return Err(anyhow!(CHANGED));
        }
        for other in sessions.iter().filter(|id| *id != session_id) {
            if let Some(waiting) = store.chat_project_move(other)? {
                return Err(anyhow!(
                    "A chat sharing these files is already waiting to become \"{}\"; cancel that first.",
                    waiting.name
                ));
            }
        }
        let requested_at = ChatsDb(&store).set_chat_project_move(
            session_id,
            &name,
            path,
            proposal,
            Some(project.is_scratch()),
        )?;
        drop(store);
        self.project_moves_waiting.store(true, Ordering::SeqCst);
        if !self.idle(&sessions).await? {
            self.emit_sessions(&sessions).await;
            return Ok(None);
        }
        let host = self.clone();
        let id = session_id.to_string();
        let made = tokio::spawn(async move { host.make_project(&id, Some(requested_at)).await })
            .await
            .unwrap_or_else(|error| Err(anyhow!("The move stopped unexpectedly: {error}")));
        match made {
            Err(error) if error.to_string() == BUSY => {
                self.emit_sessions(&sessions).await;
                Ok(None)
            }
            moved => moved.map(Some),
        }
    }

    pub(crate) async fn cancel_project_move(
        &self,
        session_id: &str,
        requested_at: Option<i64>,
    ) -> Result<bool> {
        let cancelled = ChatsDb(&Store::open()?)
            .take_chat_project_move(session_id, requested_at)?
            .is_some();
        self.emit_sessions(&[session_id.to_string()]).await;
        Ok(cancelled)
    }

    pub(crate) async fn apply_project_moves(self: &Arc<Self>) {
        if !self.project_moves_waiting.swap(false, Ordering::SeqCst) {
            return;
        }
        let waiting =
            match Store::open().and_then(|store| ChatsDb(&store).chat_project_move_sessions()) {
                Ok(waiting) => waiting,
                Err(error) => {
                    self.project_moves_waiting.store(true, Ordering::SeqCst);
                    eprintln!("orx up: could not read waiting project moves: {error}");
                    return;
                }
            };
        for session_id in waiting {
            let Ok(store) = Store::open() else {
                self.project_moves_waiting.store(true, Ordering::SeqCst);
                return;
            };
            let (source, sessions) = match scope(&store, &session_id) {
                Ok((source, _, sessions)) => (source, sessions),
                Err(_) if matches!(store.get_chat_session(&session_id), Ok(None)) => {
                    let _ = ChatsDb(&store).take_chat_project_move(&session_id, None);
                    continue;
                }
                Err(error) => {
                    self.project_moves_waiting.store(true, Ordering::SeqCst);
                    eprintln!("orx up: could not read the chats moving with {session_id}: {error}");
                    continue;
                }
            };
            drop(store);
            if !self.idle(&sessions).await.unwrap_or(false) {
                self.project_moves_waiting.store(true, Ordering::SeqCst);
                continue;
            }
            let note = match self.make_project(&session_id, None).await {
                Ok(project) => {
                    let experiments = if project.id == source.id {
                        String::new()
                    } else {
                        format!(
                            " Experiments run before the move stay in \"{}\", so new ones here can't build on them as parents.",
                            source.name
                        )
                    };
                    format!(
                        "The user made this chat the project \"{}\", at {}, and this chat now belongs to it. Your worktree keeps every file, uncommitted ones included; the project folder holds what you have committed.{experiments} Continue from where you left off.",
                        project.name, project.repo_path
                    )
                }
                Err(error) if error.to_string() == CANCELLED => continue,
                Err(error) if error.to_string() == BUSY => {
                    self.project_moves_waiting.store(true, Ordering::SeqCst);
                    continue;
                }
                Err(error) => format!(
                    "Making this chat a project of its own failed: {error}. The chat stays where it was; tell the user."
                ),
            };
            let shown = OrxDisplay {
                text: note.clone(),
                source: OrxSource {
                    kind: OrxKind::Message,
                    from: None,
                    status: None,
                    post_ids: Vec::new(),
                },
            };
            if let Err(error) = self
                .steer_message(
                    &session_id,
                    QueueMessageRequest {
                        text: format!("{ORX_MESSAGE_PREFIX}{note}"),
                        overrides: TurnOverrides::default(),
                        attachments: Vec::new(),
                        annotations: Vec::new(),
                        client_turn_id: None,
                        orx: Some(shown),
                    },
                )
                .await
            {
                eprintln!("orx up: could not tell chat {session_id} about its project: {error}");
            }
        }
    }

    async fn idle(&self, sessions: &[String]) -> Result<bool> {
        let busy = self.turns.busy().await;
        let store = Store::open()?;
        for id in sessions {
            if busy.contains(id) || self.leases().at(store.data_dir()).chat_turn_leased(id)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn make_project(
        self: &Arc<Self>,
        session_id: &str,
        requested_at: Option<i64>,
    ) -> Result<LocalProject> {
        let owners = self.owners;
        let (guarded, _, checked) = scope(&Store::open()?, session_id)?;
        let _changing = (self.project_change)(&guarded.id).ok_or_else(|| anyhow!(BUSY))?;
        let mut reserved = Vec::new();
        for id in &checked {
            let reservation = self.turns.reserve(
                id,
                Reserve::Switch {
                    allow_queued: false,
                },
            );
            reserved.push(reservation.await.ok_or_else(|| anyhow!(BUSY))?);
        }
        for id in &checked {
            for agent in agents::builtin_agents() {
                if agent.stop_idle(id).await.is_err() {
                    return Err(anyhow!(BUSY));
                }
            }
            agents::end_session(id, agents::contract::EndReason::Moved).await;
        }
        let moving = {
            let (session_id, checked) = (session_id.to_string(), checked.clone());
            let guarded = guarded.id.clone();
            tokio::task::spawn_blocking(move || -> Result<(LocalProject, Vec<String>)> {
                let store = Store::open()?;
                let request = store
                    .chat_project_move(&session_id)?
                    .filter(|request| requested_at.is_none_or(|at| at == request.requested_at))
                    .ok_or_else(|| anyhow!(CANCELLED))?;
                let moved = (|| {
                    let (project, owner, sessions) = scope(&store, &session_id)?;
                    let unchanged = project.id == guarded
                        && sessions.len() == checked.len()
                        && sessions.iter().all(|id| checked.contains(id));
                    if !unchanged {
                        return Err(anyhow!("This chat just moved; try again."));
                    }
                    if request
                        .scratch
                        .is_some_and(|scratch| scratch != project.is_scratch())
                    {
                        return Err(anyhow!(CHANGED));
                    }
                    let created = projects::relocate(
                        &store,
                        owners,
                        &project,
                        projects::Move {
                            requester: &session_id,
                            owner: &owner,
                            request: &request,
                            claim: &|| {
                                Ok(ChatsDb(&store)
                                    .take_chat_project_move(
                                        &session_id,
                                        Some(request.requested_at),
                                    )?
                                    .is_some())
                            },
                            adopt: &|project_id| {
                                ChatsDb(&store).move_chats_to_project(&sessions, project_id)
                            },
                        },
                    )?;
                    Ok((created, sessions))
                })();
                if moved
                    .as_ref()
                    .is_err_and(|error| error.to_string() != CANCELLED)
                {
                    if let Err(error) = ChatsDb(&store)
                        .take_chat_project_move(&session_id, Some(request.requested_at))
                    {
                        eprintln!(
                            "orx up: could not drop the failed move of chat {session_id}: {error}"
                        );
                    }
                }
                moved
            })
        };
        let moved = moving
            .await
            .unwrap_or_else(|error| Err(anyhow!("The move stopped unexpectedly: {error}")));
        for reservation in reserved {
            reservation.release().await;
        }
        let (created, sessions) = match moved {
            Err(error) => {
                self.emit_sessions(&checked).await;
                return Err(error);
            }
            Ok(moved) => moved,
        };
        self.emit_sessions(&sessions).await;
        Ok(created)
    }

    async fn emit_sessions(&self, sessions: &[String]) {
        let busy = self.turns.busy().await;
        let Ok(store) = Store::open() else { return };
        for id in sessions {
            if let Ok(Some(session)) = store.get_chat_session(id) {
                let session = session_json(&session, busy.contains(id));
                self.emit(ChatEvent::ChatSession {
                    session: Box::new(session),
                });
            }
        }
    }
}
