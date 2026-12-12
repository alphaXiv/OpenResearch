use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use serde::{Deserialize, Serialize};

use super::chats::TOP_LEVEL_CHATS;
use super::rows::Lossy;
use super::{
    now_ms, schema, Store, StoredAgentSelection, StoredChatMessage, StoredChatSession, StoredRun,
};
use crate::error::{anyhow, Context, Result};
use crate::local::model::{LocalExperiment, LocalProject};
use crate::workspace_state::WorkspaceState;

#[derive(Debug, Clone, QueryableByName)]
pub struct ProjectActivitySummary {
    #[diesel(sql_type = Text)]
    pub project_id: String,
    #[diesel(sql_type = BigInt)]
    pub total_agents: i64,
    #[diesel(sql_type = BigInt)]
    pub running_experiments: i64,
    #[diesel(sql_type = BigInt)]
    pub total_experiments: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    pub last_message_at: Option<i64>,
    #[diesel(sql_type = BigInt)]
    pub last_activity_at: i64,
}

#[derive(Debug, Clone)]
pub struct OverleafLink {
    pub overleaf_project_id: String,
    pub host: String,
    pub head: String,
    pub baseline: std::collections::BTreeMap<String, String>,
    pub root: String,
}

impl OverleafLink {
    pub fn project(&self) -> crate::local::overleaf::Project {
        crate::local::overleaf::Project {
            id: self.overleaf_project_id.clone(),
            host: self.host.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute: Option<ComputeDefault>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<StoredAgentSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_lit_sources: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "SlurmDefaults::is_empty")]
    pub slurm: SlurmDefaults,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k8s_namespace: Option<String>,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SlurmDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qos: Option<String>,
}

impl SlurmDefaults {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ComputeDefault {
    pub backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flavor: Option<String>,
}

impl Store {
    pub fn project_workspace_state(&self, id: &str) -> Result<Option<WorkspaceState>> {
        use schema::local_projects;
        let json: Option<serde_json::Value> = local_projects::table
            .find(id)
            .select(local_projects::workspace_state_json)
            .first(&mut *self.conn())?;
        Ok(json.and_then(WorkspaceState::from_stored))
    }

    pub fn set_project_workspace_state(
        &self,
        id: &str,
        workspace: &WorkspaceState,
    ) -> Result<bool> {
        use schema::local_projects;
        workspace.validate()?;
        Ok(diesel::update(local_projects::table.find(id))
            .set(local_projects::workspace_state_json.eq(serde_json::to_value(workspace)?))
            .execute(&mut *self.conn())?
            > 0)
    }

    pub fn project_settings(&self, id: &str) -> Result<ProjectSettings> {
        use schema::local_projects;
        let json: Option<serde_json::Value> = local_projects::table
            .find(id)
            .select(local_projects::settings_json)
            .first(&mut *self.conn())
            .optional()?
            .flatten();
        json.map_or(Ok(ProjectSettings::default()), |json| {
            serde_json::from_value(json)
                .with_context(|| format!("The settings saved for project {id} are unreadable."))
        })
    }

    pub fn update_project_settings(
        &self,
        id: &str,
        edit: impl FnOnce(&mut ProjectSettings),
    ) -> Result<ProjectSettings> {
        let tx = self.begin_immediate()?;
        if self.get_local_project(id)?.is_none() {
            return Err(anyhow!("Project {id} is not registered in the orx store."));
        }
        let mut settings = self.project_settings(id)?;
        edit(&mut settings);
        diesel::update(schema::local_projects::table.find(id))
            .set(schema::local_projects::settings_json.eq(serde_json::to_value(&settings)?))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(settings)
    }

    pub fn create_demo_snapshot(
        &self,
        project: &LocalProject,
        experiments: &[LocalExperiment],
        run: &StoredRun,
        sessions: &[StoredChatSession],
        messages: &[StoredChatMessage],
    ) -> Result<bool> {
        let tx = self.begin_immediate()?;
        let inserted = diesel::insert_or_ignore_into(schema::local_projects::table)
            .values(project)
            .execute(&mut *self.conn())?;
        if inserted == 0 {
            tx.commit()?;
            return Ok(false);
        }
        for experiment in experiments {
            diesel::insert_into(schema::local_experiments::table)
                .values(experiment)
                .execute(&mut *self.conn())?;
        }
        self.insert_run(run)?;
        for session in sessions {
            self.create_chat_session(session)?;
        }
        for message in messages {
            self.insert_chat_message(message)?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn create_local_project(&self, p: &LocalProject) -> Result<()> {
        diesel::insert_into(schema::local_projects::table)
            .values(p)
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn get_local_project(&self, id: &str) -> Result<Option<LocalProject>> {
        use schema::local_projects;
        Ok(local_projects::table
            .find(id)
            .select(LocalProject::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn get_local_project_by_slug(&self, slug: &str) -> Result<Option<LocalProject>> {
        use schema::local_projects;
        Ok(local_projects::table
            .filter(local_projects::slug.eq(slug))
            .select(LocalProject::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn list_local_projects(&self) -> Result<Vec<LocalProject>> {
        use schema::local_projects;
        Ok(local_projects::table
            .order(local_projects::updated_at.desc())
            .select(LocalProject::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn delete_local_project_with(
        &self,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        self.while_deleting("project", || {
            self.delete_local_project_locked(id, native_purge)
        })
    }

    fn delete_local_project_locked(
        &self,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        let session_ids = self
            .list_chat_sessions_by_project(id)?
            .into_iter()
            .map(|session| session.id)
            .collect::<Vec<_>>();
        self.ensure_chats_unlocked(&session_ids)?;
        let _native_deletion = native_purge
            .is_some()
            .then(|| self.lock_native_deletion())
            .transpose()?;
        self.cleanup_deleted_run_artifacts(&self.list_runs_by_project(id)?, "project")?;
        if let Some(purge) = native_purge {
            purge()?;
        }
        // A deferred read-to-write upgrade can skip SQLite's busy timeout.
        let tx = self.begin_immediate()?;
        let attachments = self
            .chat_attachment_names_where(
                "m.session_id IN (SELECT id FROM chat_sessions WHERE project_id = ?1)",
                Some(id),
            )
            .unwrap_or_default();
        let chats: Vec<String> = diesel::delete(
            schema::chat_sessions::table.filter(schema::chat_sessions::project_id.eq(id)),
        )
        .returning(schema::chat_sessions::id)
        .get_results(&mut *self.conn())?;
        self.queue_remote_cleanups("project_id", id, true)?;
        diesel::delete(schema::runs::table.filter(schema::runs::project_id.eq(id)))
            .execute(&mut *self.conn())?;
        diesel::delete(schema::local_projects::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        self.drop_chat_turn_leases(&chats)?;
        self.remove_unreferenced_chat_attachments(attachments);
        Ok(())
    }

    pub fn promote_local_project(&self, p: &LocalProject) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(&p.id))
            .set((
                local_projects::name.eq(&p.name),
                local_projects::repo_path.eq(&p.repo_path),
                local_projects::created_at.eq(p.created_at),
                local_projects::updated_at.eq(p.updated_at),
                local_projects::proposal_id.eq(&p.proposal),
            ))
            .execute(&mut *self.conn())?;
        project_found(&p.id, changed)
    }

    pub fn touch_local_project(&self, id: &str) -> Result<()> {
        use schema::local_projects;
        diesel::update(local_projects::table.find(id))
            .set(local_projects::updated_at.eq(now_ms()))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn edit_local_project(
        &self,
        id: &str,
        name: Option<&str>,
        run_command: Option<Option<&str>>,
        icon: Option<Option<&serde_json::Value>>,
    ) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                name.map(|name| local_projects::name.eq(name)),
                run_command.map(|command| local_projects::run_command.eq(command)),
                icon.map(|icon| local_projects::icon_json.eq(icon)),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn set_project_baseline_branch(&self, id: &str, branch: &str) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                local_projects::baseline_branch.eq(branch),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn set_project_github_repository(&self, id: &str, owner: &str, repo: &str) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                local_projects::github_owner.eq(owner),
                local_projects::github_repo.eq(repo),
                local_projects::github_sync_enabled.eq(false),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn set_project_github_sync(&self, id: &str, enabled: bool) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                local_projects::github_sync_enabled.eq(enabled),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn list_project_activity_summaries(&self) -> Result<Vec<ProjectActivitySummary>> {
        Ok(diesel::sql_query(
            format!(
                "WITH agent_counts AS (
                 SELECT project_id, COUNT(*) AS total_agents
                 FROM chat_sessions
                 WHERE {TOP_LEVEL_CHATS}
                 GROUP BY project_id
             ),
             experiment_counts AS (
                 SELECT project_id, COUNT(*) AS total_experiments
                 FROM local_experiments
                 GROUP BY project_id
             ),
             running_experiment_counts AS (
                 SELECT runs.project_id, COUNT(DISTINCT runs.experiment_id) AS running_experiments
                 FROM runs
                 JOIN local_experiments
                   ON local_experiments.id = runs.experiment_id
                  AND local_experiments.project_id = runs.project_id
                 WHERE runs.status IN ('starting', 'running')
                 GROUP BY runs.project_id
             ),
             latest_messages AS (
                 SELECT chat_sessions.project_id, MAX(chat_messages.created_at) AS last_message_at
                 FROM chat_messages
                 JOIN chat_sessions ON chat_sessions.id = chat_messages.session_id
                 WHERE chat_messages.role IN ('user', 'assistant')
                 GROUP BY chat_sessions.project_id
             )
             , latest_activity AS (
                 SELECT project_id, MAX(updated_at) AS last_activity_at FROM (
                     SELECT id AS project_id, updated_at FROM local_projects
                     UNION ALL SELECT project_id, updated_at FROM chat_sessions
                     UNION ALL SELECT project_id, updated_at FROM local_experiments
                     UNION ALL SELECT project_id, updated_at FROM runs
                     UNION ALL
                     SELECT chat_sessions.project_id, chat_messages.created_at
                     FROM chat_messages JOIN chat_sessions ON chat_sessions.id = chat_messages.session_id
                 ) GROUP BY project_id
             )
             SELECT local_projects.id AS project_id,
                    COALESCE(agent_counts.total_agents, 0) AS total_agents,
                    COALESCE(running_experiment_counts.running_experiments, 0)
                        AS running_experiments,
                    COALESCE(experiment_counts.total_experiments, 0) AS total_experiments,
                    latest_messages.last_message_at AS last_message_at,
                    latest_activity.last_activity_at AS last_activity_at
             FROM local_projects
             LEFT JOIN agent_counts ON agent_counts.project_id = local_projects.id
             LEFT JOIN experiment_counts ON experiment_counts.project_id = local_projects.id
             LEFT JOIN running_experiment_counts
               ON running_experiment_counts.project_id = local_projects.id
             LEFT JOIN latest_messages ON latest_messages.project_id = local_projects.id
             JOIN latest_activity ON latest_activity.project_id = local_projects.id"
            ),
        )
        .load(&mut *self.conn())?)
    }

    pub fn begin_project_move(
        &self,
        project_id: &str,
        state: &serde_json::Value,
        session_id: &str,
        requested_at: i64,
    ) -> Result<bool> {
        use schema::project_moves;
        let tx = self.begin_immediate()?;
        let unfinished = diesel::select(diesel::dsl::exists(project_moves::table.find(project_id)))
            .get_result::<bool>(&mut *self.conn())?;
        if unfinished {
            return Err(anyhow!(
                "An earlier move of this project didn't finish. Restart OpenResearch to finish or undo it, then try again."
            ));
        }
        let taken = diesel::sql_query(
            "UPDATE chat_sessions SET project_move = NULL
             WHERE id = ?1 AND project_move ->> '$.requestedAt' = ?2",
        )
        .bind::<Text, _>(session_id)
        .bind::<BigInt, _>(requested_at)
        .execute(&mut *self.conn())?;
        if taken == 0 {
            return Ok(false);
        }
        diesel::insert_into(project_moves::table)
            .values((
                project_moves::project_id.eq(project_id),
                project_moves::state.eq(state),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(true)
    }

    pub fn end_project_move(&self, project_id: &str) -> Result<()> {
        use schema::project_moves;
        diesel::delete(project_moves::table.find(project_id)).execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn project_moves_in_flight(&self) -> Result<Vec<(String, serde_json::Value)>> {
        use schema::project_moves;
        Ok(project_moves::table
            .select((project_moves::project_id, project_moves::state))
            .load(&mut *self.conn())?)
    }

    pub fn create_local_project_for_chats(
        &self,
        p: &LocalProject,
        session_ids: &[String],
    ) -> Result<()> {
        use schema::chat_sessions;
        let tx = self.begin_immediate()?;
        self.create_local_project(p)?;
        diesel::update(chat_sessions::table.filter(chat_sessions::id.eq_any(session_ids)))
            .set(chat_sessions::project_id.eq(&p.id))
            .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub fn overleaf_link(&self, project_id: &str, tex_path: &str) -> Result<Option<OverleafLink>> {
        use schema::overleaf_links as o;
        let row: Option<(String, String, String, Lossy<_>, String)> = o::table
            .find((project_id, tex_path))
            .select((
                o::overleaf_project_id,
                o::host,
                o::head,
                o::baseline,
                o::root,
            ))
            .first(&mut *self.conn())
            .optional()?;
        Ok(row.map(
            |(overleaf_project_id, host, head, baseline, root)| OverleafLink {
                overleaf_project_id,
                host,
                head,
                root,
                baseline: baseline.0,
            },
        ))
    }

    pub fn set_overleaf_link(
        &self,
        project_id: &str,
        tex_path: &str,
        link: &OverleafLink,
    ) -> Result<()> {
        use diesel::upsert::excluded;
        use schema::overleaf_links as o;
        diesel::insert_into(o::table)
            .values((
                o::project_id.eq(project_id),
                o::tex_path.eq(tex_path),
                o::overleaf_project_id.eq(&link.overleaf_project_id),
                o::host.eq(&link.host),
                o::head.eq(&link.head),
                o::baseline.eq(serde_json::to_value(&link.baseline)?),
                o::root.eq(&link.root),
            ))
            .on_conflict((o::project_id, o::tex_path))
            .do_update()
            .set((
                o::overleaf_project_id.eq(excluded(o::overleaf_project_id)),
                o::host.eq(excluded(o::host)),
                o::head.eq(excluded(o::head)),
                o::baseline.eq(excluded(o::baseline)),
                o::root.eq(excluded(o::root)),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn clear_overleaf_link(&self, project_id: &str, tex_path: &str) -> Result<()> {
        use schema::overleaf_links as o;
        diesel::delete(o::table.find((project_id, tex_path))).execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn relocate_project_paths(&self, paths: &[(String, String)]) -> Result<()> {
        use schema::local_projects;
        let tx = self.begin_immediate()?;
        for (old, new) in paths {
            diesel::update(local_projects::table.filter(local_projects::repo_path.eq(old)))
                .set(local_projects::repo_path.eq(new))
                .execute(&mut *self.conn())?;
        }
        tx.commit()
    }
}

fn project_found(id: &str, changed: usize) -> Result<()> {
    if changed == 0 {
        return Err(anyhow!("Project {id} was not found."));
    }
    Ok(())
}
