use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::json;

use super::{
    session_json, ChatHost, OrxDisplay, OrxKind, OrxSource, TurnGuard, TurnOverrides, TurnState,
    ORX_MESSAGE_PREFIX,
};
use crate::error::{anyhow, Result};
use crate::local::model::LocalProject;
use crate::local::projects::{self, Moved};
use crate::store::Store;

pub type ProjectChangeGuard = Box<dyn Fn(&str, ProjectHold) -> Option<Box<dyn Send>> + Send + Sync>;

pub enum ProjectHold {
    Change,
    Receive,
}

use projects::MOVE_CANCELLED as CANCELLED;
const CHANGED: &str =
    "This chat's project changed in another window; open the chat again to try again.";
const BUSY: &str = "A chat is busy.";
const NO_TARGET: &str = "That project no longer exists; choose another.";

struct Scope {
    project: LocalProject,
    owners: Vec<String>,
    sessions: Vec<String>,
}

fn scope(store: &Store, session_id: &str, joining: bool) -> Result<Scope> {
    let session = store
        .get_chat_session(session_id)?
        .ok_or_else(|| anyhow!("Chat {session_id} was not found."))?;
    let project = store
        .get_local_project(&session.project_id)?
        .ok_or_else(|| anyhow!("Project {} was not found.", session.project_id))?;
    let mut chats = Vec::new();
    for chat in store.list_chat_sessions_by_project(&project.id)? {
        let chat_owner = store.chat_worktree_owner(&chat.id)?;
        chats.push((chat.id, chat_owner));
    }
    let mut owners = vec![store.chat_worktree_owner(session_id)?];
    if joining && project.is_scratch() {
        for (_, chat_owner) in &chats {
            if !owners.contains(chat_owner) {
                owners.push(chat_owner.clone());
            }
        }
    } else if joining {
        let mut next = 0;
        while let Some(delegator) = owners.get(next).cloned() {
            for (chat, _) in chats.iter().filter(|(_, owner)| *owner == delegator) {
                for delegate in store.chat_delegates_of(chat)? {
                    let delegate_owner = chats
                        .iter()
                        .find(|(id, _)| *id == delegate)
                        .map(|(_, owner)| owner);
                    if let Some(owner) = delegate_owner.filter(|owner| !owners.contains(owner)) {
                        owners.push(owner.clone());
                    }
                }
            }
            next += 1;
        }
    }
    let sessions = chats
        .into_iter()
        .filter(|(_, chat_owner)| project.is_scratch() || owners.contains(chat_owner))
        .map(|(id, _)| id)
        .collect();
    Ok(Scope {
        project,
        owners,
        sessions,
    })
}

fn joining(store: &Store, session_id: &str) -> Result<bool> {
    Ok(store
        .chat_project_move(session_id)?
        .is_some_and(|request| request.target.is_some()))
}

fn joined_note(
    source: &LocalProject,
    project: &LocalProject,
    renamed: &[(PathBuf, PathBuf)],
) -> String {
    let from = if source.is_scratch() {
        String::new()
    } else {
        format!(" from \"{}\"", source.name)
    };
    let mut note = format!(
        "The user moved this chat{from} into the project \"{}\", at {}, and this chat now belongs to it. \
         Your worktree keeps every file and commit, uncommitted ones included, on a history of its own beside the project's {} branch; \
         merge that branch in when you need the project's code. Experiments run before the move stay where they were, so new ones here can't build on them as parents. \
         The artifacts came along.",
        project.name, project.repo_path, project.baseline_branch
    );
    if !renamed.is_empty() {
        let list = renamed
            .iter()
            .map(|(from, to)| format!("{} is now {}", from.display(), to.display()))
            .collect::<Vec<_>>()
            .join("; ");
        note.push_str(&format!(
            " The project already had other files at some of their paths, so these arrived under new names: {list}."
        ));
    }
    note.push_str(" Continue from where you left off.");
    note
}

impl ChatHost {
    pub async fn move_to_new_project(
        self: &Arc<Self>,
        session_id: &str,
        name: &str,
        path: &str,
        seen: Option<(&str, bool)>,
        proposal: Option<&str>,
    ) -> Result<Option<Moved>> {
        let (name, _) = projects::new_project_place(name, path)?;
        self.request_move(session_id, &name, path, None, seen, proposal)
            .await
    }

    pub async fn move_to_existing_project(
        self: &Arc<Self>,
        session_id: &str,
        target: &str,
        seen: Option<(&str, bool)>,
        proposal: Option<&str>,
    ) -> Result<Option<Moved>> {
        let store = Store::open()?;
        let project = store
            .get_local_project(target)?
            .ok_or_else(|| anyhow!(NO_TARGET))?;
        if project.is_scratch() {
            return Err(anyhow!(
                "Chats move only into a project with a name; choose another."
            ));
        }
        let current = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("Chat {session_id} was not found."))?
            .project_id;
        if current == project.id {
            return Err(anyhow!("This chat is already in \"{}\".", project.name));
        }
        drop(store);
        self.request_move(
            session_id,
            &project.name,
            &project.repo_path,
            Some(&project.id),
            seen,
            proposal,
        )
        .await
    }

    async fn request_move(
        self: &Arc<Self>,
        session_id: &str,
        name: &str,
        path: &str,
        target: Option<&str>,
        seen: Option<(&str, bool)>,
        proposal: Option<&str>,
    ) -> Result<Option<Moved>> {
        let store = Store::open()?;
        let Scope {
            project, sessions, ..
        } = scope(&store, session_id, target.is_some())?;
        if seen.is_some_and(|seen| seen != (project.id.as_str(), project.is_scratch())) {
            return Err(anyhow!(CHANGED));
        }
        for other in store.chat_project_move_sessions()? {
            let Some(waiting) = store
                .chat_project_move(&other)?
                .filter(|_| other != session_id)
            else {
                continue;
            };
            let takes_this = waiting.target.is_some()
                && scope(&store, &other, true)?
                    .sessions
                    .iter()
                    .any(|id| id == session_id);
            if sessions.contains(&other) || takes_this {
                return Err(anyhow!(
                    "A chat moving with this one is already waiting to move to \"{}\"; cancel that first.",
                    waiting.name
                ));
            }
        }
        let requested_at = store.set_chat_project_move(
            session_id,
            name,
            path,
            proposal,
            Some(project.is_scratch()),
            target,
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
        if !self.project_moves_waiting.swap(false, Ordering::SeqCst) {
            return;
        }
        let waiting = match Store::open().and_then(|store| store.chat_project_move_sessions()) {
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
            let scoped = joining(&store, &session_id)
                .and_then(|joins| scope(&store, &session_id, joins).map(|scope| (joins, scope)));
            let (joins, source, sessions) = match scoped {
                Ok((
                    joins,
                    Scope {
                        project, sessions, ..
                    },
                )) => (joins, project, sessions),
                Err(_) if matches!(store.get_chat_session(&session_id), Ok(None)) => {
                    let _ = store.take_chat_project_move(&session_id, None);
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
                Ok(Moved {
                    project,
                    joined: true,
                    renamed,
                }) => joined_note(&source, &project, &renamed),
                Ok(Moved { project, .. }) => {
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
                Err(error) if joins => format!(
                    "Moving this chat into another project failed: {}. The chat stays where it was; tell the user.",
                    error.to_string().trim_end_matches('.')
                ),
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
    ) -> Result<Moved> {
        let (guarded, checked, target) = {
            let store = Store::open()?;
            let target = store
                .chat_project_move(session_id)?
                .and_then(|request| request.target);
            let scope = scope(&store, session_id, target.is_some())?;
            (scope.project, scope.sessions, target)
        };
        let mut _changing = Vec::new();
        if let Some(begin) = self.project_change.get() {
            _changing.push(begin(&guarded.id, ProjectHold::Change).ok_or_else(|| anyhow!(BUSY))?);
            if let Some(target) = &target {
                _changing.push(begin(target, ProjectHold::Receive).ok_or_else(|| anyhow!(BUSY))?);
            }
        }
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
            tokio::task::spawn_blocking(move || -> Result<(Moved, Vec<String>)> {
                let store = Store::open()?;
                let request = store
                    .chat_project_move(&session_id)?
                    .filter(|request| requested_at.is_none_or(|at| at == request.requested_at))
                    .filter(|request| request.target == target)
                    .ok_or_else(|| anyhow!(CANCELLED))?;
                let moved = (|| {
                    let Scope {
                        project,
                        owners,
                        sessions,
                    } = scope(&store, &session_id, target.is_some())?;
                    let owner = &owners[0];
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
                    if let Some(target) = &target {
                        let target = store
                            .get_local_project(target)?
                            .ok_or_else(|| anyhow!(NO_TARGET))?;
                        let moved = projects::join_project(
                            &store,
                            &project,
                            &target,
                            &session_id,
                            &owners,
                            &sessions,
                            &request,
                        )?;
                        return Ok((moved, sessions));
                    }
                    let created = if project.is_scratch() {
                        let worktree = crate::local::git::existing_session_worktree_path(
                            &store, &project, owner,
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
                            owner,
                            &sessions,
                            &request,
                        )
                    }?;
                    let moved = Moved {
                        project: created,
                        joined: false,
                        renamed: Vec::new(),
                    };
                    Ok((moved, sessions))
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
                self.emit("chat.session", json!({ "session": session }));
            }
        }
    }
}
