//! Moving a chat between projects: a chat without a project becomes one, a chat
//! in a project moves into a new one, and either joins a project that exists.
//! Each changes where the chat's files live, so it waits until the chats
//! involved are idle; a request made while one runs is kept in the store and
//! carried out when its turn ends.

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

/// Takes a project for one change, or refuses while another change to it or a
/// data-directory move is under way; the change lasts until the box drops.
pub type ProjectChangeGuard = Box<dyn Fn(&str, ProjectHold) -> Option<Box<dyn Send>> + Send + Sync>;

/// How a move holds a project.
pub enum ProjectHold {
    /// Its files change: no other change or deletion meanwhile.
    Change,
    /// Chats arrive in it: only its deletion waits.
    Receive,
}

use projects::MOVE_CANCELLED as CANCELLED;
const CHANGED: &str =
    "This chat's project changed in another window; open the chat again to try again.";
/// A chat started a turn, or the project another change, before the move could begin.
const BUSY: &str = "A chat is busy.";
const NO_TARGET: &str = "That project no longer exists; choose another.";

/// The chats that move with one, and the worktrees they work in.
struct Scope {
    project: LocalProject,
    /// Every worktree that moves, by the chat that owns it, the moving chat's first.
    owners: Vec<String>,
    sessions: Vec<String>,
}

/// The chats whose files move with `session_id`: every chat of a scratch
/// project, else the chat and the side chats in its worktree. A chat `joining`
/// an existing project also takes the delegates below it that work in
/// worktrees of their own, with their side chats.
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

/// Whether the chat's waiting move, if any, joins an existing project.
fn joining(store: &Store, session_id: &str) -> Result<bool> {
    Ok(store
        .chat_project_move(session_id)?
        .is_some_and(|request| request.target.is_some()))
}

/// What a chat that joined `project` from `source` is told when its turn ends.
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
    /// Makes `session_id`'s chat a project named `name` at `path` now if its
    /// chats are idle, else once its turn ends, returning `None` meanwhile.
    /// `seen`, when given, is the project the asker saw and whether it was a chat
    /// without a project; a move made meanwhile elsewhere refuses the request
    /// instead of moving the chat again. `proposal` is the agent proposal the
    /// user confirmed, kept on the project.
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

    /// Moves `session_id`'s chat, with the chats that move with it, into the
    /// existing project `target` now if they are idle, else once its turn ends,
    /// returning `None` meanwhile. `seen` and `proposal` are as for
    /// [`Self::move_to_new_project`].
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
        // A second move of the same files would act on whatever the first left,
        // as would a move of a chat that another chat's waiting join takes along.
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
        // Every move starts as a waiting one, which the move takes as it records
        // itself, so a crash at any point leaves the request or the move.
        let requested_at = store.set_chat_project_move(
            session_id,
            name,
            path,
            proposal,
            Some(project.is_scratch()),
            target,
        )?;
        drop(store);
        // Set before anything can stop this request, so a later pass finds the move.
        self.project_moves_waiting.store(true, Ordering::SeqCst);
        if !self.idle(&sessions).await? {
            self.emit_sessions(&sessions).await;
            return Ok(None);
        }
        // Its own task, so a request that goes away doesn't let go of the chats mid-move.
        let host = self.clone();
        let id = session_id.to_string();
        let made = tokio::spawn(async move { host.make_project(&id, Some(requested_at)).await })
            .await
            .unwrap_or_else(|error| Err(anyhow!("The move stopped unexpectedly: {error}")));
        match made {
            // A turn started first: wait for it like any request made mid-turn.
            Err(error) if error.to_string() == BUSY => {
                self.emit_sessions(&sessions).await;
                Ok(None)
            }
            moved => moved.map(Some),
        }
    }

    /// Whether there was a waiting move to cancel, the one requested at
    /// `requested_at` when given; `false` once it has started or been replaced.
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

    /// Carries out every waiting move whose chats are idle now: as a turn ends,
    /// and when the dashboard starts.
    pub async fn apply_project_moves(self: &Arc<Self>) {
        // Cleared first, so a move stored meanwhile sets it again.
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
                    // A chat split from a project leaves its experiments there.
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
                // A turn that started first keeps it waiting.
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

    /// Carries out the chat's waiting move once its chats can be held; with
    /// `requested_at`, only that request, not one that replaced it.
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
        // Held until the store names the chats' project; another change waits its turn like a busy chat.
        let mut _changing = Vec::new();
        if let Some(begin) = self.project_change.get() {
            _changing.push(begin(&guarded.id, ProjectHold::Change).ok_or_else(|| anyhow!(BUSY))?);
            if let Some(target) = &target {
                _changing.push(begin(target, ProjectHold::Receive).ok_or_else(|| anyhow!(BUSY))?);
            }
        }
        // Each chat whose files move is held until they are in place, in a state
        // Stop leaves alone; a message sent meanwhile is refused until it ends.
        let mut reserved = Vec::new();
        for id in &checked {
            let reservation = TurnGuard::claim_idle(self, id, TurnState::Switching);
            reserved.push(reservation.await.ok_or_else(|| anyhow!(BUSY))?);
        }
        // Stopped so their next turn starts with the new project's playbook. A Claude
        // child still owing a reply for background work would lose it, so the move waits.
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
                    // Read again: another move may have just changed it.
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
                // A move refused before it took its request takes it now, so it isn't tried again.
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

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use super::*;

    struct Held(Arc<AtomicUsize>);

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// A host whose projects are busy with another change while `busy` holds,
    /// and the number of changes it holds open.
    fn host() -> (Arc<ChatHost>, Arc<AtomicBool>, Arc<AtomicUsize>) {
        let host = Arc::new(ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            Arc::new(crate::local::claude::ClaudeHost::new()),
        ));
        let busy = Arc::new(AtomicBool::new(true));
        let held = Arc::new(AtomicUsize::new(0));
        host.set_project_change_guard(Box::new({
            let (busy, held) = (busy.clone(), held.clone());
            move |_, _| {
                if busy.load(Ordering::SeqCst) {
                    return None;
                }
                held.fetch_add(1, Ordering::SeqCst);
                Some(Box::new(Held(held.clone())))
            }
        }));
        (host, busy, held)
    }

    /// A chat without a project, with `chats` chats in it.
    fn scratch_chats(store: &Store, chats: usize) -> (LocalProject, Vec<String>) {
        // `scratch_project` reuses one no chat uses yet, so tests take turns claiming it.
        static CLAIMING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _claiming = CLAIMING.lock().unwrap();
        let scratch = projects::scratch_project(store).unwrap();
        let sessions = (0..chats).map(|_| chat_in(store, &scratch, None)).collect();
        (scratch, sessions)
    }

    fn target() -> PathBuf {
        std::env::temp_dir()
            .join(format!("orx-project-move-{}", uuid::Uuid::new_v4()))
            .join("probes")
    }

    #[tokio::test]
    async fn a_move_waits_while_the_project_is_busy_and_runs_once_it_is_free() {
        let (host, busy, held) = host();
        let store = Store::open().unwrap();
        let (scratch, sessions) = scratch_chats(&store, 1);
        let session = &sessions[0];
        let target = target();
        let path = target.to_str().unwrap();

        let waiting = host
            .move_to_new_project(session, "Probes", path, Some((&scratch.id, true)), None)
            .await
            .unwrap();

        assert!(waiting.is_none());
        let waiting = store.chat_project_move(session).unwrap().unwrap();
        assert_eq!(
            (waiting.name.as_str(), waiting.path.as_str()),
            ("Probes", path)
        );
        assert!(store
            .get_local_project(&scratch.id)
            .unwrap()
            .unwrap()
            .is_scratch());
        assert!(!target.exists());

        busy.store(false, Ordering::SeqCst);
        let created = host
            .move_to_new_project(session, "Probes", path, Some((&scratch.id, true)), None)
            .await
            .unwrap()
            .unwrap()
            .project;

        assert_eq!(created.id, scratch.id);
        assert!(!created.is_scratch());
        assert!(target.join(".git").is_dir());
        assert_eq!(held.load(Ordering::SeqCst), 0);
        assert_eq!(store.chat_project_move(session).unwrap(), None);
        let _ = std::fs::remove_dir_all(target.parent().unwrap());
    }

    #[tokio::test]
    async fn a_move_refuses_requests_made_against_what_has_changed() {
        let (host, _busy, _held) = host();
        let store = Store::open().unwrap();
        let (scratch, sessions) = scratch_chats(&store, 2);
        let path = target();
        let path = path.to_str().unwrap();

        // A dialog opened before the chat became a project asks for the other kind of move.
        let stale = host
            .move_to_new_project(
                &sessions[0],
                "Probes",
                path,
                Some((&scratch.id, false)),
                None,
            )
            .await
            .err()
            .unwrap();
        assert_eq!(stale.to_string(), CHANGED);
        let elsewhere = host
            .move_to_new_project(&sessions[0], "Probes", path, Some(("other", true)), None)
            .await
            .err()
            .unwrap();
        assert_eq!(elsewhere.to_string(), CHANGED);

        host.move_to_new_project(
            &sessions[0],
            "Probes",
            path,
            Some((&scratch.id, true)),
            None,
        )
        .await
        .unwrap();
        let requested_at = store
            .chat_project_move(&sessions[0])
            .unwrap()
            .unwrap()
            .requested_at;

        // The files already wait to move with the first chat.
        let second = host
            .move_to_new_project(&sessions[1], "Other", path, Some((&scratch.id, true)), None)
            .await
            .err()
            .unwrap()
            .to_string();
        assert!(
            second.contains("already waiting to move to \"Probes\""),
            "{second}"
        );
        assert_eq!(store.chat_project_move(&sessions[1]).unwrap(), None);

        // Requests made faster than the clock ticks, or after one was cancelled,
        // each name only themselves, so a stale cancel can't call off the newer one.
        let replaced = store
            .set_chat_project_move(&sessions[0], "Probes", path, None, Some(true), None)
            .unwrap();
        assert!(host
            .cancel_project_move(&sessions[0], Some(replaced))
            .await
            .unwrap());
        let again = store
            .set_chat_project_move(&sessions[0], "Probes", path, None, Some(true), None)
            .unwrap();
        assert!(requested_at < replaced && replaced < again);
        for stale in [requested_at, replaced] {
            assert!(!host
                .cancel_project_move(&sessions[0], Some(stale))
                .await
                .unwrap());
        }
        assert!(host
            .cancel_project_move(&sessions[0], Some(again))
            .await
            .unwrap());
        assert_eq!(store.chat_project_move(&sessions[0]).unwrap(), None);
        assert!(store
            .get_local_project(&scratch.id)
            .unwrap()
            .unwrap()
            .is_scratch());
    }

    #[tokio::test]
    async fn a_waiting_move_keeps_the_proposal_it_confirmed() {
        let (host, busy, _held) = host();
        let store = Store::open().unwrap();
        let (scratch, sessions) = scratch_chats(&store, 1);
        let session = &sessions[0];
        let target = target();
        let path = target.to_str().unwrap();

        host.move_to_new_project(
            session,
            "Probes",
            path,
            Some((&scratch.id, true)),
            Some("toolu_create"),
        )
        .await
        .unwrap();

        let waiting = store.chat_project_move(session).unwrap().unwrap();
        assert_eq!(waiting.proposal.as_deref(), Some("toolu_create"));
        let chat = store.get_chat_session(session).unwrap().unwrap();
        let shown = crate::local::chat::session_json_with(Some(&store), &chat, false);
        assert_eq!(shown["pendingProject"]["proposal"], "toolu_create");

        busy.store(false, Ordering::SeqCst);
        let created = host.make_project(session, None).await.unwrap().project;

        assert_eq!(created.id, scratch.id);
        assert_eq!(created.proposal.as_deref(), Some("toolu_create"));
        assert_eq!(
            store
                .get_local_project(&scratch.id)
                .unwrap()
                .unwrap()
                .proposal,
            created.proposal
        );
        let _ = std::fs::remove_dir_all(target.parent().unwrap());
    }

    /// A project with a Git repository of its own, at a new folder.
    fn existing_project(store: &Store) -> LocalProject {
        let path = target();
        std::fs::create_dir_all(&path).unwrap();
        for args in [
            &["init", "--quiet", "-b", "main"][..],
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@e",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "initial",
            ],
        ] {
            let status = crate::process::command("git")
                .current_dir(&path)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        }
        projects::create_project(
            store,
            &format!("Probes {}", uuid::Uuid::new_v4()),
            path.to_str().unwrap(),
            Default::default(),
        )
        .unwrap()
    }

    fn chat_in(store: &Store, project: &LocalProject, side_of: Option<&str>) -> String {
        let session = format!("ses_{}", uuid::Uuid::new_v4());
        crate::local::chat::steering_tests::add_chat_session(store, &session);
        store.conn_execute_for_tests(&format!(
            "UPDATE chat_sessions SET project_id = '{}', side_parent_session_id = {} WHERE id = '{session}'",
            project.id,
            side_of.map_or("NULL".to_string(), |parent| format!("'{parent}'"))
        ));
        session
    }

    #[test]
    fn a_chat_joining_a_project_takes_the_delegates_below_it() {
        let store = Store::open().unwrap();
        let project = existing_project(&store);
        let owner = chat_in(&store, &project, None);
        let side = chat_in(&store, &project, Some(&owner));
        // A delegate in a worktree of its own, with a side chat, and one it delegated to in turn.
        let delegate = chat_in(&store, &project, None);
        store.record_chat_delegate(&delegate, &owner, true).unwrap();
        let delegate_side = chat_in(&store, &project, Some(&delegate));
        let nested = chat_in(&store, &project, None);
        store
            .record_chat_delegate(&nested, &delegate, false)
            .unwrap();
        let unrelated = chat_in(&store, &project, None);

        let joining = scope(&store, &owner, true).unwrap();
        let mut sessions = joining.sessions.clone();
        sessions.sort();
        let mut expected = vec![
            owner.clone(),
            side.clone(),
            delegate.clone(),
            delegate_side,
            nested.clone(),
        ];
        expected.sort();
        assert_eq!(sessions, expected);
        let mut owners = joining.owners.clone();
        owners.sort();
        let mut expected_owners = vec![owner.clone(), delegate.clone(), nested.clone()];
        expected_owners.sort();
        assert_eq!(owners, expected_owners);
        assert!(!joining.sessions.contains(&unrelated));

        // A new project takes only the chat's own worktree, as before.
        let mut splitting = scope(&store, &owner, false).unwrap().sessions;
        splitting.sort();
        let mut expected = vec![owner, side];
        expected.sort();
        assert_eq!(splitting, expected);
        let _ = std::fs::remove_dir_all(Path::new(&project.repo_path).parent().unwrap());
    }

    #[tokio::test]
    async fn a_chat_joins_an_existing_project_once_the_projects_are_free() {
        let (host, busy, held) = host();
        let store = Store::open().unwrap();
        let (scratch, sessions) = scratch_chats(&store, 2);
        let target = existing_project(&store);

        let refused = host
            .move_to_existing_project(&sessions[0], &scratch.id, None, None)
            .await
            .err()
            .unwrap();
        assert!(refused.to_string().contains("with a name"), "{refused}");

        let waiting = host
            .move_to_existing_project(
                &sessions[0],
                &target.id,
                Some((&scratch.id, true)),
                Some("toolu_move"),
            )
            .await
            .unwrap();
        assert!(waiting.is_none());
        let chat = store.get_chat_session(&sessions[0]).unwrap().unwrap();
        let shown = crate::local::chat::session_json_with(Some(&store), &chat, false);
        assert_eq!(shown["pendingProject"]["target"], target.id.as_str());
        assert_eq!(shown["pendingProject"]["name"], target.name.as_str());

        busy.store(false, Ordering::SeqCst);
        let moved = host
            .move_to_existing_project(&sessions[0], &target.id, Some((&scratch.id, true)), None)
            .await
            .unwrap()
            .unwrap();

        assert_eq!(moved.project.id, target.id);
        for session in &sessions {
            let chat = store.get_chat_session(session).unwrap().unwrap();
            assert_eq!(chat.project_id, target.id);
        }
        assert!(store.get_local_project(&scratch.id).unwrap().is_none());
        assert_eq!(held.load(Ordering::SeqCst), 0);
        assert_eq!(store.chat_project_move(&sessions[0]).unwrap(), None);

        let again = host
            .move_to_existing_project(&sessions[1], &target.id, None, None)
            .await
            .err()
            .unwrap();
        assert!(again.to_string().contains("already in"), "{again}");
        let _ = std::fs::remove_dir_all(Path::new(&target.repo_path).parent().unwrap());
    }

    #[tokio::test]
    async fn a_delegate_waits_on_the_join_that_takes_it_along() {
        let (host, _busy, _held) = host();
        let store = Store::open().unwrap();
        let project = existing_project(&store);
        let target = existing_project(&store);
        let owner = chat_in(&store, &project, None);
        let delegate = chat_in(&store, &project, None);
        store
            .record_chat_delegate(&delegate, &owner, false)
            .unwrap();
        store
            .set_chat_project_move(
                &owner,
                &target.name,
                &target.repo_path,
                None,
                Some(false),
                Some(&target.id),
            )
            .unwrap();

        let refused = host
            .move_to_existing_project(&delegate, &target.id, None, None)
            .await
            .err()
            .unwrap()
            .to_string();

        assert!(refused.contains("already waiting to move to"), "{refused}");
        assert_eq!(store.chat_project_move(&delegate).unwrap(), None);
        for project in [&project, &target] {
            let _ = std::fs::remove_dir_all(Path::new(&project.repo_path).parent().unwrap());
        }
    }

    #[test]
    fn a_chat_that_joined_is_told_where_it_is_and_what_was_renamed() {
        let project = |name: &str, repo: PathBuf| LocalProject {
            id: name.into(),
            name: name.into(),
            slug: name.into(),
            github_owner: String::new(),
            github_repo: String::new(),
            github_sync_enabled: false,
            baseline_branch: "main".into(),
            repo_path: repo.to_string_lossy().into_owned(),
            run_command: None,
            paper_id: None,
            icon: None,
            proposal: None,
            created_at: 0,
            updated_at: 0,
        };
        let source = project("Probes", PathBuf::from("/home/me/probes"));
        let target = project("Tokenizer lab", PathBuf::from("/home/me/lab"));
        let scratch = project("No project", projects::scratch_root().join("s"));
        let renamed = [(PathBuf::from("report.md"), PathBuf::from("report (2).md"))];

        let note = joined_note(&source, &target, &renamed);

        assert!(note.contains("from \"Probes\""), "{note}");
        assert!(note.contains("/home/me/lab"), "{note}");
        assert!(note.contains("report.md is now report (2).md"), "{note}");
        assert!(!joined_note(&scratch, &target, &[]).contains("from \""));
    }
}
