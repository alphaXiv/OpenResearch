use super::schema::project_env_vars;
use super::Store;
use diesel::prelude::*;
use system::error::Result;

#[derive(Debug, Clone, PartialEq, Eq, Queryable, Selectable)]
#[diesel(table_name = project_env_vars, check_for_backend(diesel::sqlite::Sqlite))]
pub struct ProjectEnvVar {
    pub key: String,
    pub value: String,
    pub description: Option<String>,
}

impl Store {
    pub fn project_env(&self, project_id: &str) -> Result<Vec<ProjectEnvVar>> {
        Ok(project_env_vars::table
            .filter(project_env_vars::project_id.eq(project_id))
            .order((project_env_vars::created_at, project_env_vars::key))
            .select(ProjectEnvVar::as_select())
            .load(&mut *self.conn())?)
    }
}
