use std::path::Path;

use system::error::{anyhow, Result};

pub struct AgentSkillResource {
    pub path: &'static str,
    pub content: &'static str,
}

pub struct AgentSkill {
    pub name: &'static str,
    pub content: &'static str,
    pub resources: &'static [AgentSkillResource],
}

impl AgentSkill {
    pub fn description(&self) -> String {
        crate::skills::uploaded::parse_frontmatter(self.content)
            .map(|frontmatter| frontmatter.description)
            .unwrap_or_default()
    }
}

static BUNDLED: &[AgentSkill] = include!(concat!(env!("OUT_DIR"), "/agent_skills.rs"));

pub const RETIRED_SKILL_NAMES: &[&str] = &[
    "orx-lit",
    "orx-compute-k8s",
    "orx-evidence",
    "orx-logs",
    "orx-instances",
];

const FULL_ONLY: &[&str] = &["orx-create"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillSet {
    Local,
    Full,
}

pub fn skills(set: SkillSet) -> Vec<&'static AgentSkill> {
    BUNDLED
        .iter()
        .filter(|skill| set == SkillSet::Full || !FULL_ONLY.contains(&skill.name))
        .collect()
}

pub fn find(name: &str, set: SkillSet) -> Option<&'static AgentSkill> {
    let want = name.trim();
    skills(set)
        .into_iter()
        .find(|s| s.name == want || s.name.strip_prefix("orx-") == Some(want))
}

pub fn find_resource(
    path: &str,
    set: SkillSet,
) -> Option<(&'static AgentSkill, &'static AgentSkillResource)> {
    let (skill_name, requested) = path.trim().split_once('/')?;
    let skill = find(skill_name, set)?;
    let exact = requested.trim();
    let shorthand = format!("references/{exact}.md");
    skill
        .resources
        .iter()
        .find(|resource| resource.path == exact || resource.path == shorthand)
        .map(|resource| (skill, resource))
}

pub fn ensure_session_skills(worktree: &Path, skills_dir_rel: &str) -> Result<()> {
    let base = worktree.join(skills_dir_rel);
    for name in RETIRED_SKILL_NAMES {
        let dir = base.join(name);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(anyhow!("Could not remove {}: {}", dir.display(), error));
            }
        }
    }
    for skill in skills(SkillSet::Local) {
        let dir = base.join(skill.name);
        if dir.exists() {
            std::fs::remove_dir_all(&dir)
                .map_err(|e| anyhow!("Could not refresh {}: {}", dir.display(), e))?;
        }
        std::fs::create_dir_all(&dir)
            .map_err(|e| anyhow!("Could not create {}: {}", dir.display(), e))?;
        let path = dir.join("SKILL.md");
        std::fs::write(&path, skill.content)
            .map_err(|e| anyhow!("Could not write {}: {}", path.display(), e))?;
        for resource in skill.resources {
            let resource_path = dir.join(resource.path);
            let parent = resource_path
                .parent()
                .ok_or_else(|| anyhow!("Invalid skill resource path {}", resource.path))?;
            std::fs::create_dir_all(parent)
                .map_err(|e| anyhow!("Could not create {}: {}", parent.display(), e))?;
            std::fs::write(&resource_path, resource.content)
                .map_err(|e| anyhow!("Could not write {}: {}", resource_path.display(), e))?;
        }
    }
    Ok(())
}
