use super::*;

/// A variable saved for one project. For that project's agents and runs it
/// overrides the same key in `~/.openresearch/env`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEnvVar {
    pub key: String,
    pub value: String,
    pub description: Option<String>,
}

impl Store {
    pub fn project_env(&self, project_id: &str) -> Result<Vec<ProjectEnvVar>> {
        let mut statement = self.conn.prepare(
            "SELECT key, value, description FROM project_env_vars
             WHERE project_id = ?1 ORDER BY created_at, key",
        )?;
        let rows = statement.query_map([project_id], |row| {
            Ok(ProjectEnvVar {
                key: row.get(0)?,
                value: row.get(1)?,
                description: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Saves `value`, keeping the key's description.
    pub fn set_project_env(&self, project_id: &str, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO project_env_vars (project_id, key, value, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (project_id, key) DO UPDATE SET value = excluded.value",
            params![project_id, key, value, now_ms()],
        )?;
        Ok(())
    }

    pub fn delete_project_env(&self, project_id: &str, key: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM project_env_vars WHERE project_id = ?1 AND key = ?2",
            params![project_id, key],
        )?;
        Ok(())
    }

    /// Descriptions of the variables in `~/.openresearch/env`, by key.
    pub fn env_descriptions(&self) -> Result<std::collections::HashMap<String, String>> {
        let mut statement = self
            .conn
            .prepare("SELECT key, description FROM env_var_descriptions")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Describes a project's variable, or with no project one in
    /// `~/.openresearch/env`. An empty description clears it. With
    /// `only_if_missing`, an existing description is kept.
    pub fn describe_env(
        &self,
        project_id: Option<&str>,
        key: &str,
        description: &str,
        only_if_missing: bool,
    ) -> Result<()> {
        let description = description.trim();
        let description = (!description.is_empty()).then_some(description);
        let keep = if only_if_missing {
            " AND description IS NULL"
        } else {
            ""
        };
        match (project_id, description) {
            (Some(project), _) => {
                self.conn.execute(
                    &format!(
                        "UPDATE project_env_vars SET description = ?3
                         WHERE project_id = ?1 AND key = ?2{keep}"
                    ),
                    params![project, key, description],
                )?;
            }
            (None, Some(description)) => {
                let update = if only_if_missing {
                    "NOTHING"
                } else {
                    "UPDATE SET description = excluded.description"
                };
                self.conn.execute(
                    &format!(
                        "INSERT INTO env_var_descriptions (key, description) VALUES (?1, ?2)
                         ON CONFLICT (key) DO {update}"
                    ),
                    params![key, description],
                )?;
            }
            (None, None) if !only_if_missing => {
                self.conn
                    .execute("DELETE FROM env_var_descriptions WHERE key = ?1", [key])?;
            }
            (None, None) => {}
        }
        Ok(())
    }
}
