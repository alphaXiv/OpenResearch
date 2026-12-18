use std::collections::HashMap;

use store::Store;
use system::error::Result;

use crate::db::ProjectsDb;

pub fn saved(
    store: &store::Store,
    project_id: &str,
) -> Result<std::collections::HashMap<String, String>> {
    Ok(merge(crate::project_env(store, project_id)?))
}

pub fn merge(project_vars: Vec<crate::ProjectEnvVar>) -> std::collections::HashMap<String, String> {
    let mut env: std::collections::HashMap<_, _> =
        system::shell_env::list_synced_env().into_iter().collect();
    env.extend(project_vars.into_iter().map(|var| (var.key, var.value)));
    env
}

pub fn descriptions(store: &Store) -> Result<HashMap<String, String>> {
    ProjectsDb(store).env_descriptions()
}

pub fn save(store: &Store, project_id: Option<&str>, key: &str, value: &str) -> Result<()> {
    match project_id {
        Some(project) => ProjectsDb(store).set_project_env(project, key, value),
        None => system::shell_env::write_synced_env_var(key, value),
    }
}

pub fn describe(
    store: &Store,
    project_id: Option<&str>,
    key: &str,
    description: &str,
    only_if_missing: bool,
) -> Result<()> {
    ProjectsDb(store).describe_env(project_id, key, description, only_if_missing)
}

pub fn remove(store: &Store, project_id: Option<&str>, key: &str) -> Result<()> {
    match project_id {
        Some(project) => ProjectsDb(store).delete_project_env(project, key),
        None => {
            system::shell_env::remove_synced_env_var(key)?;
            ProjectsDb(store).describe_env(None, key, "", false)
        }
    }
}
