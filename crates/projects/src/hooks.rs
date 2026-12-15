use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub trait SkillAgent {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn session_skills_dir(&self) -> Option<&'static str>;
    fn native_skill_roots(&self) -> Vec<PathBuf>;
    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)>;
}

pub trait Hooks: Send + Sync {
    fn demo_slug(&self) -> &'static str;
    fn demo_origin(&self, owner: &str, repo: &str) -> Option<PathBuf>;
    fn demo_start_ref(&self, owner: &str, repo: &str, session_id: &str) -> Option<&'static str>;
    fn relocate_agent_sessions(&self, from: &Path, to: &Path);
    fn skill_agents(&self) -> Vec<Box<dyn SkillAgent>>;
    fn chat_skill_agent(&self, id: &str) -> Option<Box<dyn SkillAgent>>;
}

static HOOKS: OnceLock<&'static dyn Hooks> = OnceLock::new();

pub fn install_hooks(hooks: &'static dyn Hooks) {
    HOOKS.get_or_init(|| hooks);
}

pub(crate) fn hooks() -> &'static dyn Hooks {
    *HOOKS
        .get()
        .expect("orx installs the project hooks before it starts")
}
