use super::schema;
use super::ChatsDb;
use compute::StoredRun;
use diesel::prelude::*;
use store::StoredChatSession;
use store::{LocalExperiment, LocalProject};
use system::error::Result;
use turns::db::StoredChatMessage;

impl ChatsDb<'_> {
    pub fn create_demo_snapshot(
        self,
        owners: store::Owners,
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
        runs::Runs::copy_project(self.0, experiments, std::slice::from_ref(run))?;
        for session in sessions {
            self.create_chat_session(session)?;
        }
        for session in sessions {
            let messages: Vec<_> = messages
                .iter()
                .filter(|message| message.session_id == session.id)
                .cloned()
                .collect();
            turns::Turns::set_branch(
                self.0,
                owners,
                &session.id,
                &messages,
                session.active_leaf_id.as_deref(),
                None,
            )?;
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
        let _native_deletion = native_purge
            .is_some()
            .then(|| self.lock_native_deletion())
            .transpose()?;
        let (chats, attachments) = runs::Runs::delete_project(
            self.0,
            leases,
            id,
            || match native_purge {
                Some(purge) => purge(),
                None => Ok(()),
            },
            || {
                let attachments = self
                    .chat_attachment_names_where(super::sessions::AttachmentScope::Project(id))
                    .unwrap_or_default();
                let chats: Vec<String> = diesel::delete(
                    schema::chat_sessions::table.filter(schema::chat_sessions::project_id.eq(id)),
                )
                .returning(schema::chat_sessions::id)
                .get_results(&mut *self.conn())?;
                Ok((chats, attachments))
            },
        )?;
        leases.at(self.data_dir()).drop_chat_turn_leases(&chats)?;
        self.remove_unreferenced_chat_attachments(leases, attachments);
        Ok(())
    }
}
