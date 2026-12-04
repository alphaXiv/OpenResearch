use diesel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::store::schema::{local_experiments, local_projects};

#[derive(
    Debug, Clone, Serialize, Deserialize, Queryable, QueryableByName, Selectable, Insertable,
)]
#[diesel(table_name = local_projects, check_for_backend(diesel::sqlite::Sqlite))]
#[serde(rename_all = "camelCase")]
pub struct LocalProject {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub github_owner: String,
    pub github_repo: String,
    pub github_sync_enabled: bool,
    pub baseline_branch: String,
    pub repo_path: String,
    pub run_command: Option<String>,
    pub paper_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[diesel(column_name = icon_json)]
    pub icon: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[diesel(column_name = proposal_id)]
    pub proposal: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl LocalProject {
    pub fn github_enabled(&self) -> bool {
        self.github_sync_enabled && self.has_github_repository()
    }

    pub fn has_github_repository(&self) -> bool {
        !self.github_owner.trim().is_empty() && !self.github_repo.trim().is_empty()
    }

    pub fn is_scratch(&self) -> bool {
        std::path::Path::new(&self.repo_path).starts_with(super::projects::scratch_root())
    }

    pub fn is_unnamed_scratch(&self) -> bool {
        self.is_scratch() && self.name == super::projects::UNNAMED_SCRATCH
    }

    pub fn github_url(&self) -> Option<String> {
        self.has_github_repository().then(|| {
            format!(
                "https://github.com/{}/{}",
                self.github_owner, self.github_repo
            )
        })
    }
}

#[derive(Debug, Clone, Deserialize, Queryable, QueryableByName, Selectable, Insertable)]
#[diesel(table_name = local_experiments, check_for_backend(diesel::sqlite::Sqlite))]
#[serde(rename_all = "camelCase")]
pub struct LocalExperiment {
    pub id: String,
    pub project_id: String,
    pub parent_experiment_id: Option<String>,
    pub slug: String,
    pub branch_name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub run_command: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub chat_session_id: Option<String>,
    pub archived: bool,
}

impl Serialize for LocalExperiment {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire<'a> {
            id: &'a str,
            project_id: &'a str,
            parent_experiment_id: Option<&'a str>,
            slug: &'a str,
            branch_name: &'a str,
            title: Option<&'a str>,
            description: Option<&'a str>,
            run_command: &'a str,
            agent_status: &'static str,
            created_at: i64,
            updated_at: i64,
            chat_session_id: Option<&'a str>,
            archived: bool,
        }
        Wire {
            id: &self.id,
            project_id: &self.project_id,
            parent_experiment_id: self.parent_experiment_id.as_deref(),
            slug: &self.slug,
            branch_name: &self.branch_name,
            title: self.title.as_deref(),
            description: self.description.as_deref(),
            run_command: &self.run_command,
            agent_status: "idle",
            created_at: self.created_at,
            updated_at: self.updated_at,
            chat_session_id: self.chat_session_id.as_deref(),
            archived: self.archived,
        }
        .serialize(serializer)
    }
}

impl LocalExperiment {
    pub fn display_name(&self) -> &str {
        match self.title.as_deref() {
            Some(t) if !t.trim().is_empty() => t,
            _ => &self.slug,
        }
    }
}
