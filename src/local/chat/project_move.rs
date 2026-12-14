use crate::store::StoreExt;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::json;

use super::{
    session_json, ChatHost, OrxDisplay, OrxKind, OrxSource, TurnGuard, TurnOverrides, TurnState,
    ORX_MESSAGE_PREFIX,
};
use crate::error::{anyhow, Result};
use crate::local::model::LocalProject;
use crate::local::projects;
use crate::store::Store;
use crate::ui_event::UiEvent;

pub type ProjectChangeGuard = Box<dyn Fn(&str) -> Option<Box<dyn Send>> + Send + Sync>;

use projects::MOVE_CANCELLED as CANCELLED;
const CHANGED: &str =
    "This chat's project changed in another window; open the chat again to try again.";
const BUSY: &str = "A chat is busy.";

fn scope(store: &Store, session_id: &str) -> Result<(LocalProject, String, Vec<String>)> {
    let session = store
        .get_chat_session(session_id)?
        .ok_or_else(|| anyhow!("Chat {session_id} was not found."))?;
    let project = store
        .get_local_project(&session.project_id)?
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

impl ChatHost {
    pub async fn move_to_new_project(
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
        let requested_at = store.set_chat_project_move(
            session_id,
            &name,
            path,
            proposal,
            Some(project.is_scratch()),
        )?;
        drop(store);
        self.chats
            .project_moves_waiting
            .store(true, Ordering::SeqCst);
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

    pub async fn cancel_project_move(
        &self,
        session_id: &str,
        requested_at: Option<i64>,
    ) -> Result<bool> {
        let cancelled = Store::open()?
            .take_chat_project_move(session_id, requested_at)?
            .is_some();
        self.emit_sessions(&[session_id.to_string()]).await;
        Ok(cancelled)
    }

    pub async fn apply_project_moves(self: &Arc<Self>) {
        if !self
            .chats
            .project_moves_waiting
            .swap(false, Ordering::SeqCst)
        {
            return;
        }
        let waiting = match Store::open().and_then(|store| store.chat_project_move_sessions()) {
            Ok(waiting) => waiting,
            Err(error) => {
                self.chats
                    .project_moves_waiting
                    .store(true, Ordering::SeqCst);
                eprintln!("orx up: could not read waiting project moves: {error}");
                return;
            }
        };
        for session_id in waiting {
            let Ok(store) = Store::open() else {
                self.chats
                    .project_moves_waiting
                    .store(true, Ordering::SeqCst);
                return;
            };
            let (source, sessions) = match scope(&store, &session_id) {
                Ok((source, _, sessions)) => (source, sessions),
                Err(_) if matches!(store.get_chat_session(&session_id), Ok(None)) => {
                    let _ = store.take_chat_project_move(&session_id, None);
                    continue;
                }
                Err(error) => {
                    self.chats
                        .project_moves_waiting
                        .store(true, Ordering::SeqCst);
                    eprintln!("orx up: could not read the chats moving with {session_id}: {error}");
                    continue;
                }
            };
            drop(store);
            if !self.idle(&sessions).await.unwrap_or(false) {
                self.chats
                    .project_moves_waiting
                    .store(true, Ordering::SeqCst);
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
                    self.chats.project_moves_waiting.store(true, Ordering::SeqCst);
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
                    format!("{ORX_MESSAGE_PREFIX}{note}"),
                    TurnOverrides::default(),
                    Vec::new(),
                    Vec::new(),
                    None,
                    Some(shown),
                )
                .await
            {
                eprintln!("orx up: could not tell chat {session_id} about its project: {error}");
            }
        }
    }

    async fn idle(&self, sessions: &[String]) -> Result<bool> {
        let busy = self.busy_sessions().await;
        let store = Store::open()?;
        for id in sessions {
            if busy.contains(id) || store.chat_turn_leased(id)? {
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
        let (guarded, _, checked) = scope(&Store::open()?, session_id)?;
        let _changing = match self.chats.project_change.get() {
            Some(begin) => Some(begin(&guarded.id).ok_or_else(|| anyhow!(BUSY))?),
            None => None,
        };
        let mut reserved = Vec::new();
        for id in &checked {
            let reservation = TurnGuard::claim_idle(self, id, TurnState::Switching);
            reserved.push(reservation.await.ok_or_else(|| anyhow!(BUSY))?);
        }
        for id in &checked {
            if self.claude.stop_idle(id).await.is_err() {
                return Err(anyhow!(BUSY));
            }
            self.opencode.kill_session(id).await;
            self.codex.kill_session(id).await;
            self.acp.stop(id).await;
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
                    let created = if project.is_scratch() {
                        let worktree = crate::local::git::existing_session_worktree_path(
                            &store, &project, &owner,
                        )?;
                        projects::promote_scratch_project(
                            &store,
                            &project,
                            &session_id,
                            Some(&worktree),
                            &request,
                        )
                    } else {
                        projects::split_chat_project(
                            &store,
                            &project,
                            &session_id,
                            &owner,
                            &sessions,
                            &request,
                            &projects::relocate_opencode_sessions,
                        )
                    }?;
                    Ok((created, sessions))
                })();
                if moved
                    .as_ref()
                    .is_err_and(|error| error.to_string() != CANCELLED)
                {
                    if let Err(error) =
                        store.take_chat_project_move(&session_id, Some(request.requested_at))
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
        for reservation in &mut reserved {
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
        let busy = self.busy_sessions().await;
        let Ok(store) = Store::open() else { return };
        for id in sessions {
            if let Ok(Some(session)) = store.get_chat_session(id) {
                let session = session_json(&session, busy.contains(id));
                self.emit(UiEvent::ChatSession {
                    session: json!(session),
                });
            }
        }
    }
}
