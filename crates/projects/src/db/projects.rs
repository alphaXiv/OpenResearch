use super::schema;
use super::ProjectsDb;
use account::StoredAgentSelection;
use diesel::prelude::*;
use diesel::sql_types::{Nullable, Text};
use serde::{Deserialize, Serialize};
use store::rows::Lossy;
use store::ComputeDefault;
use store::LocalProject;
use store::SlurmDefaults;
use system::error::{anyhow, Context, Result};
use system::now_ms;

#[derive(Debug, Clone)]
pub struct ProjectActivitySummary {
    pub project_id: String,
    pub total_agents: i64,
    pub running_experiments: i64,
    pub total_experiments: i64,
    pub last_message_at: Option<i64>,
    pub last_activity_at: i64,
}

#[derive(Debug, Clone)]
pub struct ArtifactMove {
    pub id: i32,
    pub old_slug: String,
    pub new_slug: String,
    pub state: String,
}

#[derive(Debug, Clone)]
pub struct OverleafLink {
    pub overleaf_project_id: String,
    pub host: String,
    pub head: String,
    pub baseline: std::collections::BTreeMap<String, String>,
    pub root: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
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

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = schema::local_projects, check_for_backend(diesel::sqlite::Sqlite))]
struct ProjectRow {
    id: String,
    name: String,
    slug: String,
    github_owner: String,
    github_repo: String,
    github_sync_enabled: bool,
    baseline_branch: String,
    repo_path: String,
    run_command: Option<String>,
    paper_id: Option<String>,
    #[diesel(column_name = icon_json)]
    icon: Option<serde_json::Value>,
    #[diesel(column_name = proposal_id)]
    proposal: Option<String>,
    created_at: i64,
    updated_at: i64,
}

store::mirror_rows!(
    ProjectRow,
    LocalProject,
    [
        id,
        name,
        slug,
        github_owner,
        github_repo,
        github_sync_enabled,
        baseline_branch,
        repo_path,
        run_command,
        paper_id,
        icon,
        proposal,
        created_at,
        updated_at,
    ]
);

pub fn get_local_project(store: &store::Store, id: &str) -> Result<Option<LocalProject>> {
    use schema::local_projects;
    Ok(local_projects::table
        .find(id)
        .select(ProjectRow::as_select())
        .first(&mut *store.conn())
        .optional()?
        .map(LocalProject::from))
}

pub fn project_name(project: store_sql::Fragment<Text>) -> store_sql::Fragment<Nullable<Text>> {
    use schema::local_projects;
    store_sql::fragment(
        local_projects::table
            .filter(local_projects::id.eq(project))
            .select(local_projects::name)
            .single_value(),
    )
}

impl ProjectsDb<'_> {
    pub fn project_workspace_json(self, id: &str) -> Result<Option<serde_json::Value>> {
        use schema::local_projects;
        Ok(local_projects::table
            .find(id)
            .select(local_projects::workspace_state_json)
            .first(&mut *self.conn())?)
    }

    pub fn set_project_workspace_json<T: Serialize>(self, id: &str, workspace: &T) -> Result<bool> {
        use schema::local_projects;
        Ok(diesel::update(local_projects::table.find(id))
            .set(local_projects::workspace_state_json.eq(serde_json::to_value(workspace)?))
            .execute(&mut *self.conn())?
            > 0)
    }

    pub fn project_settings(self, id: &str) -> Result<ProjectSettings> {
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
        self,
        id: &str,
        edit: impl FnOnce(&mut ProjectSettings),
    ) -> Result<ProjectSettings> {
        let tx = self.begin_immediate()?;
        if get_local_project(self.0, id)?.is_none() {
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

    pub fn create_local_project_if_absent(self, p: &LocalProject) -> Result<bool> {
        let inserted = diesel::insert_or_ignore_into(schema::local_projects::table)
            .values(ProjectRow::from(p))
            .execute(&mut *self.conn())?;
        Ok(inserted != 0)
    }

    pub fn delete_local_project(self, id: &str) -> Result<()> {
        diesel::delete(schema::local_projects::table.find(id)).execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn create_local_project(self, p: &LocalProject) -> Result<()> {
        diesel::insert_into(schema::local_projects::table)
            .values(ProjectRow::from(p))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn get_local_project_by_slug(self, slug: &str) -> Result<Option<LocalProject>> {
        use schema::local_projects;
        Ok(local_projects::table
            .filter(local_projects::slug.eq(slug))
            .select(ProjectRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(LocalProject::from))
    }

    pub fn list_local_projects(self) -> Result<Vec<LocalProject>> {
        use schema::local_projects;
        Ok(local_projects::table
            .order(local_projects::updated_at.desc())
            .select(ProjectRow::as_select())
            .load(&mut *self.conn())?
            .into_iter()
            .map(LocalProject::from)
            .collect())
    }

    pub fn promote_local_project(self, p: &LocalProject) -> Result<()> {
        use schema::{local_projects, project_artifact_moves};
        let tx = self.begin_immediate()?;
        let old_slug: Option<String> = local_projects::table
            .find(&p.id)
            .select(local_projects::slug)
            .first(&mut *self.conn())
            .optional()?;
        let changed = diesel::update(local_projects::table.find(&p.id))
            .set((
                local_projects::name.eq(&p.name),
                local_projects::slug.eq(&p.slug),
                local_projects::repo_path.eq(&p.repo_path),
                local_projects::updated_at.eq(p.updated_at),
                local_projects::proposal_id.eq(&p.proposal),
            ))
            .execute(&mut *self.conn())?;
        project_found(&p.id, changed)?;
        if let Some(old_slug) = old_slug {
            if old_slug != p.slug {
                diesel::insert_into(project_artifact_moves::table)
                    .values((
                        project_artifact_moves::project_id.eq(&p.id),
                        project_artifact_moves::old_slug.eq(&old_slug),
                        project_artifact_moves::new_slug.eq(&p.slug),
                    ))
                    .execute(&mut *self.conn())?;
            }
        }
        tx.commit()
    }

    pub fn project_artifact_moves(self) -> Result<Vec<ArtifactMove>> {
        use schema::project_artifact_moves;
        Ok(project_artifact_moves::table
            .order(project_artifact_moves::id.asc())
            .select((
                project_artifact_moves::id,
                project_artifact_moves::old_slug,
                project_artifact_moves::new_slug,
                project_artifact_moves::state,
            ))
            .load::<(i32, String, String, String)>(&mut *self.conn())?
            .into_iter()
            .map(|(id, old_slug, new_slug, state)| ArtifactMove {
                id,
                old_slug,
                new_slug,
                state,
            })
            .collect())
    }

    pub fn mark_project_artifact_move_staged(self, id: i32) -> Result<()> {
        use schema::project_artifact_moves;
        diesel::update(project_artifact_moves::table.find(id))
            .set(project_artifact_moves::state.eq("staged"))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn delete_project_artifact_move(self, id: i32) -> Result<()> {
        use schema::project_artifact_moves;
        diesel::delete(project_artifact_moves::table.find(id)).execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn touch_local_project(self, id: &str) -> Result<()> {
        use schema::local_projects;
        diesel::update(local_projects::table.find(id))
            .set(local_projects::updated_at.eq(now_ms()))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn edit_local_project(
        self,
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

    pub fn set_project_baseline_branch(self, id: &str, branch: &str) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                local_projects::baseline_branch.eq(branch),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn set_project_github_repository(self, id: &str, owner: &str, repo: &str) -> Result<()> {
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

    pub fn set_project_github_sync(self, id: &str, enabled: bool) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                local_projects::github_sync_enabled.eq(enabled),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn list_project_activity_summaries(
        self,
        owners: store::Owners,
    ) -> Result<Vec<ProjectActivitySummary>> {
        use schema::local_projects;
        let project = || store_sql::fragment(local_projects::id);
        let rows = local_projects::table
            .select((
                local_projects::id,
                owners.chats.top_level_chat_count(project()),
                owners.runs.running_experiment_count(project()),
                owners.runs.experiment_count(project()),
                owners.chats.last_message_at(project(), true),
                (
                    local_projects::updated_at,
                    owners.chats.last_chat_update(project()),
                    owners.runs.last_experiment_update(project()),
                    owners.runs.last_run_update(project()),
                    owners.chats.last_message_at(project(), false),
                ),
            ))
            .load::<(
                String,
                Option<i64>,
                Option<i64>,
                Option<i64>,
                Option<i64>,
                (i64, Option<i64>, Option<i64>, Option<i64>, Option<i64>),
            )>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(
                |(
                    project_id,
                    total_agents,
                    running_experiments,
                    total_experiments,
                    last_message_at,
                    (updated_at, chats, experiments, runs, messages),
                )| ProjectActivitySummary {
                    project_id,
                    total_agents: total_agents.unwrap_or(0),
                    running_experiments: running_experiments.unwrap_or(0),
                    total_experiments: total_experiments.unwrap_or(0),
                    last_message_at,
                    last_activity_at: [chats, experiments, runs, messages]
                        .into_iter()
                        .flatten()
                        .fold(updated_at, i64::max),
                },
            )
            .collect())
    }

    pub fn begin_project_move(
        self,
        project_id: &str,
        state: &serde_json::Value,
        claim: &dyn Fn() -> Result<bool>,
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
        if !claim()? {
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

    pub fn end_project_move(self, project_id: &str) -> Result<()> {
        use schema::project_moves;
        diesel::delete(project_moves::table.find(project_id)).execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn project_moves_in_flight(self) -> Result<Vec<(String, serde_json::Value)>> {
        use schema::project_moves;
        Ok(project_moves::table
            .select((project_moves::project_id, project_moves::state))
            .load(&mut *self.conn())?)
    }

    pub fn create_local_project_for_chats(
        self,
        p: &LocalProject,
        adopt: &dyn Fn(&str) -> Result<()>,
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        self.create_local_project(p)?;
        adopt(&p.id)?;
        tx.commit()
    }

    pub fn overleaf_link(self, project_id: &str, tex_path: &str) -> Result<Option<OverleafLink>> {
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
        self,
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

    pub fn clear_overleaf_link(self, project_id: &str, tex_path: &str) -> Result<()> {
        use schema::overleaf_links as o;
        diesel::delete(o::table.find((project_id, tex_path))).execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn relocate_project_paths(self, paths: &[(String, String)]) -> Result<()> {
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
