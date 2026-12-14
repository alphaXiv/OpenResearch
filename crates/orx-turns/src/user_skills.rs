use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::harness::{chat_harness, registry, Harness};
use orx_projects::user_skills as skills;

pub use orx_projects::user_skills::*;

fn skills_of(harness: &dyn Harness, plugin_dirs: Vec<(String, PathBuf)>) -> AgentSkills {
    AgentSkills {
        id: harness.id().to_string(),
        name: harness.name().to_string(),
        native_roots: harness.native_skill_roots(),
        plugin_dirs,
        names_from_dirs: harness.id() == "antigravity",
        // Cursor's skill loader can ignore CURSOR_CONFIG_DIR even when its config respects it.
        loads_by_path: harness.id() == "cursor",
    }
}

pub fn agents() -> Vec<AgentSkills> {
    registry()
        .iter()
        .filter(|harness| harness.session_skills_dir().is_some())
        .map(|harness| skills_of(harness.as_ref(), harness.plugin_skills_dirs()))
        .collect()
}

pub fn session_dir(harness: Option<&str>) -> Option<&'static str> {
    harness
        .and_then(chat_harness)
        .and_then(|agent| agent.session_skills_dir())
}

pub fn list() -> (Vec<UserSkill>, Vec<SkillDiscovery>) {
    skills::list(agents())
}

pub fn list_for_harness(harness: Option<&str>) -> Vec<UserSkill> {
    skills::list_for_harness(agents, harness)
}

pub fn fingerprint(harness: &str) -> Option<u64> {
    let agent = chat_harness(harness).map(|agent| skills_of(agent.as_ref(), Vec::new()));
    skills::fingerprint(harness, agent.as_ref())
}

pub fn list_project_skills(repo: &Path, harness: Option<&str>) -> Vec<UserSkill> {
    skills::list_project_skills(repo, session_dir(harness))
}

pub fn content(name: &str, harness: Option<&str>, project_repo: Option<&Path>) -> Option<String> {
    skills::content(agents, name, harness, session_dir(harness), project_repo)
}

pub fn delete(name: &str) -> Result<()> {
    skills::delete(agents, name)
}

pub fn instructions(
    name: &str,
    harness: Option<&str>,
    worktree: Option<&Path>,
    project_repo: Option<&Path>,
) -> Option<String> {
    skills::instructions(
        agents,
        name,
        harness,
        session_dir(harness),
        worktree,
        project_repo,
    )
}
