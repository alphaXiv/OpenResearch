use diesel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::schema::{local_experiments, local_projects};

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    Queryable,
    QueryableByName,
    Selectable,
    Insertable,
    schemars::JsonSchema,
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
    #[schemars(schema_with = "orx_system::icon_schema::project_icon_schema")]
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
        std::path::Path::new(&self.repo_path).starts_with(scratch_root())
    }

    pub fn is_unnamed_scratch(&self) -> bool {
        self.is_scratch() && self.name == UNNAMED_SCRATCH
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

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    Queryable,
    QueryableByName,
    Selectable,
    Insertable,
    schemars::JsonSchema,
)]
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
    #[diesel(
        select_expression = diesel::dsl::sql::<diesel::sql_types::Text>("'idle'"),
        select_expression_type = diesel::expression::SqlLiteral<diesel::sql_types::Text>,
        skip_insertion,
        sql_type = diesel::sql_types::Text
    )]
    pub agent_status: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub chat_session_id: Option<String>,
    pub archived: bool,
}

impl LocalExperiment {
    pub fn display_name(&self) -> &str {
        match self.title.as_deref() {
            Some(t) if !t.trim().is_empty() => t,
            _ => &self.slug,
        }
    }
}

pub fn scratch_root() -> std::path::PathBuf {
    crate::data_dir().join("scratch")
}

pub const UNNAMED_SCRATCH: &str = "No project";
