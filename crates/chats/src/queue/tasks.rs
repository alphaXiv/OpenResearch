use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use super::TaskDependency;
use crate::db::{ChatStore, ChatsDb};
use crate::Chats;
use store::Store;
use system::error::{anyhow, Result};

impl Chats {
    pub(crate) fn check_queued_dependencies(self: &Arc<Self>) {
        let sessions: Vec<_> = self.queued.lock().unwrap().keys().cloned().collect();
        for session in sessions {
            self.check_task_dependencies(&session);
        }
    }

    pub(crate) fn check_task_dependencies(self: &Arc<Self>, session_id: &str) {
        let tasks: HashSet<_> = self
            .queued
            .lock()
            .unwrap()
            .get(session_id)
            .into_iter()
            .flatten()
            .filter_map(|item| item.after_task.clone())
            .collect();
        if tasks.is_empty() {
            return;
        }
        let host = self.clone();
        let id = session_id.to_owned();
        tokio::spawn(async move {
            for task in tasks {
                if let Err(error) = host.release_finished_task(&id, &task).await {
                    eprintln!(
                        "orx up: keeping messages queued for task {} in {id}: {error:#}",
                        task.id
                    );
                }
            }
        });
    }

    async fn release_finished_task(
        self: &Arc<Self>,
        id: &str,
        task: &TaskDependency,
    ) -> Result<()> {
        let store = Store::open()?;
        let agent = store
            .get_chat_session(id)?
            .and_then(|session| agents::agent(&session.harness))
            .ok_or_else(|| anyhow!("Chat agent unavailable."))?;
        let background = agent
            .background()
            .ok_or_else(|| anyhow!("Task status unavailable."))?;
        let status = background.task_status(id, &task.id).await?;
        if status.owner != task.owner {
            return Err(anyhow!("The original task process is no longer connected."));
        }
        if status.running {
            return Ok(());
        }
        let _submission = self.lock_submission(id).await;
        let _mutation = self.queue_persistence.lock().unwrap();
        let mut changed = false;
        {
            let mut map = self.queued.lock().unwrap();
            for item in map
                .get_mut(id)
                .into_iter()
                .flatten()
                .filter(|item| item.after_task.as_ref() == Some(task))
            {
                let mut ready = item.clone();
                ready.after_task = None;
                ChatsDb(&store)
                    .update_queued_chat_message(&ready.id, &serde_json::to_value(&ready)?)?;
                *item = ready;
                changed = true;
            }
        }
        if changed {
            self.emit_queued(id);
            if self.drains_queue(id) {
                self.kick_queue(id.to_owned(), Duration::ZERO);
            }
        }
        Ok(())
    }

    pub(crate) async fn prioritize_queued(
        self: &Arc<Self>,
        id: &str,
        item_id: &str,
    ) -> Result<bool> {
        let _submission = self.lock_submission(id).await;
        let _mutation = self.queue_persistence.lock().unwrap();
        let store = Store::open()?;
        let rows = ChatsDb(&store).list_queued_chat_messages_for_session(id)?;
        let Some(first) = rows.first() else {
            return Ok(false);
        };
        {
            let map = self.queued.lock().unwrap();
            let Some(queue) = map.get(id) else {
                return Ok(false);
            };
            let Some(index) = queue.iter().position(|item| item.id == item_id) else {
                return Ok(false);
            };
            if queue.iter().take(index + 1).any(|item| {
                item.agent.is_some() || !item.orx.is_empty() || item.dispatch_error.is_some()
            }) || self.steer_pending(id, item_id)
            {
                return Ok(false);
            }
            if index == 0 {
                return Ok(true);
            }
        }
        if !ChatsDb(&store).prioritize_queued_chat_message(id, item_id, first.created_at)? {
            return Ok(false);
        }
        self.refresh_persisted_queue_locked(id, &store)?;
        if self.drains_queue(id) {
            self.kick_queue(id.to_owned(), Duration::ZERO);
        }
        Ok(true)
    }
}
