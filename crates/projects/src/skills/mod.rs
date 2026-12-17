pub(crate) mod bundled;
pub(crate) mod catalog;
pub(crate) mod templates;
pub(crate) mod uploaded;

use std::path::Path;

use system::error::Result;

pub use bundled::{
    find, find_resource, skills as bundled, AgentSkill, AgentSkillResource, SkillSet,
    RETIRED_SKILL_NAMES,
};
pub use catalog::{Skill, CATALOG};
pub use templates::{list as templates, save_upload as save_template, LatexTemplate};
pub use uploaded::{
    delete, fingerprint, list_uploaded as list, save_upload as save, strip_frontmatter, UserSkill,
};

pub struct Context<'a> {
    pub has_request: bool,
    pub github_enabled: bool,
    pub harness: Option<&'a agents::Harness>,
    pub worktree: Option<&'a Path>,
    pub project_repo: Option<&'a Path>,
}

pub enum Instructions {
    Builtin { name: &'static str, text: String },
    User(String),
}

pub fn instructions(name: &str, cx: &Context) -> Option<Instructions> {
    if let Some(skill) = CATALOG
        .iter()
        .find(|skill| skill.name.eq_ignore_ascii_case(name))
    {
        return catalog::instructions(skill.name, cx.has_request, cx.github_enabled).map(|text| {
            Instructions::Builtin {
                name: skill.name,
                text,
            }
        });
    }
    if let Some(skill) = bundled(SkillSet::Local)
        .into_iter()
        .find(|skill| skill.name == name)
    {
        return Some(Instructions::Builtin {
            name: skill.name,
            text: format!(
                "Use the bundled `{0}` skill: run `orx skill {0}` and follow it.",
                skill.name
            ),
        });
    }
    uploaded::instructions(name, cx.harness, cx.worktree, cx.project_repo).map(Instructions::User)
}

pub fn selects_project_skill(token: &str) -> bool {
    matches!(
        uploaded::parse_selection(token),
        Some((_, uploaded::SkillSelection::Project))
    )
}

pub fn install_into(worktree: &Path, skills_dir: Option<&str>) -> Result<()> {
    if let Some(dir) = skills_dir {
        bundled::ensure_session_skills(worktree, dir)?;
        uploaded::write_into_session(worktree, dir)?;
    }
    templates::write_into_session(worktree)
}
