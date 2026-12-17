use super::ChatsDb;
use diesel::prelude::*;
use store::{schema, StoredChatSession, StoredRun};
use store::{LocalExperiment, LocalProject};
use system::error::Result;
use turns::db::StoredChatMessage;

impl ChatsDb<'_> {
    pub fn create_demo_snapshot(
        self,
        project: &LocalProject,
        experiments: &[LocalExperiment],
        run: &StoredRun,
        sessions: &[StoredChatSession],
        messages: &[StoredChatMessage],
    ) -> Result<bool> {
        let tx = self.begin_immediate()?;
        if !projects::create_if_absent(self.0, project)? {
            tx.commit()?;
            return Ok(false);
        }
        for experiment in experiments {
            runs::Runs::insert_local_experiment(self.0, experiment)?;
        }
        runs::Runs::insert_run(self.0, run)?;
        for session in sessions {
            self.create_chat_session(session)?;
        }
        for message in messages {
            turns::db::TurnsDb(self.0).insert_chat_message(message)?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn delete_local_project_with(
        self,
        leases: &system::lease::Leases,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        runs::Runs::while_deleting(self.0, leases, "project", || {
            self.delete_local_project_locked(leases, id, native_purge)
        })
    }

    fn delete_local_project_locked(
        self,
        leases: &system::lease::Leases,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        let _native_deletion = native_purge
            .is_some()
            .then(|| self.lock_native_deletion())
            .transpose()?;
        runs::Runs::cleanup_deleted_run_artifacts(
            self.0,
            &runs::Runs::list_runs_by_project(self.0, id)?,
            "project",
        )?;
        if let Some(purge) = native_purge {
            purge()?;
        }
        // A deferred read-to-write upgrade can skip SQLite's busy timeout.
        let tx = self.begin_immediate()?;
        let attachments = self
            .chat_attachment_names_where(
                "session_id IN (SELECT id FROM chat_sessions WHERE project_id = ?1)",
                Some(id),
            )
            .unwrap_or_default();
        let chats: Vec<String> = diesel::delete(
            schema::chat_sessions::table.filter(schema::chat_sessions::project_id.eq(id)),
        )
        .returning(schema::chat_sessions::id)
        .get_results(&mut *self.conn())?;
        runs::Runs::delete_project_runs(self.0, id)?;
        projects::delete_row(self.0, id)?;
        tx.commit()?;
        leases.at(self.data_dir()).drop_chat_turn_leases(&chats)?;
        self.remove_unreferenced_chat_attachments(leases, attachments);
        Ok(())
    }
}
