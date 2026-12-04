use diesel::prelude::*;

use super::schema::{env_var_descriptions, project_env_vars};
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEnvVar {
    pub key: String,
    pub value: String,
    pub description: Option<String>,
}

impl Store {
    pub fn project_env(&self, project_id: &str) -> Result<Vec<ProjectEnvVar>> {
        let rows: Vec<(String, String, Option<String>)> = project_env_vars::table
            .filter(project_env_vars::project_id.eq(project_id))
            .order((project_env_vars::created_at, project_env_vars::key))
            .select((
                project_env_vars::key,
                project_env_vars::value,
                project_env_vars::description,
            ))
            .load(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|(key, value, description)| ProjectEnvVar {
                key,
                value,
                description,
            })
            .collect())
    }

    pub fn set_project_env(&self, project_id: &str, key: &str, value: &str) -> Result<()> {
        diesel::insert_into(project_env_vars::table)
            .values((
                project_env_vars::project_id.eq(project_id),
                project_env_vars::key.eq(key),
                project_env_vars::value.eq(value),
                project_env_vars::created_at.eq(now_ms()),
            ))
            .on_conflict((project_env_vars::project_id, project_env_vars::key))
            .do_update()
            .set(project_env_vars::value.eq(value))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn delete_project_env(&self, project_id: &str, key: &str) -> Result<()> {
        diesel::delete(
            project_env_vars::table
                .filter(project_env_vars::project_id.eq(project_id))
                .filter(project_env_vars::key.eq(key)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn env_descriptions(&self) -> Result<std::collections::HashMap<String, String>> {
        let rows: Vec<(String, String)> = env_var_descriptions::table
            .select((env_var_descriptions::key, env_var_descriptions::description))
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().collect())
    }

    pub fn describe_env(
        &self,
        project_id: Option<&str>,
        key: &str,
        description: &str,
        only_if_missing: bool,
    ) -> Result<()> {
        let description = description.trim();
        let description = (!description.is_empty()).then_some(description);
        match (project_id, description) {
            (Some(project), _) => {
                let rows = project_env_vars::table
                    .filter(project_env_vars::project_id.eq(project))
                    .filter(project_env_vars::key.eq(key));
                let set = project_env_vars::description.eq(description);
                if only_if_missing {
                    diesel::update(rows.filter(project_env_vars::description.is_null()))
                        .set(set)
                        .execute(&mut *self.conn())?;
                } else {
                    diesel::update(rows).set(set).execute(&mut *self.conn())?;
                }
            }
            (None, Some(description)) => {
                let insert = diesel::insert_into(env_var_descriptions::table)
                    .values((
                        env_var_descriptions::key.eq(key),
                        env_var_descriptions::description.eq(description),
                    ))
                    .on_conflict(env_var_descriptions::key);
                if only_if_missing {
                    insert.do_nothing().execute(&mut *self.conn())?;
                } else {
                    insert
                        .do_update()
                        .set(env_var_descriptions::description.eq(description))
                        .execute(&mut *self.conn())?;
                }
            }
            (None, None) if !only_if_missing => {
                diesel::delete(
                    env_var_descriptions::table.filter(env_var_descriptions::key.eq(key)),
                )
                .execute(&mut *self.conn())?;
            }
            (None, None) => {}
        }
        Ok(())
    }
}
