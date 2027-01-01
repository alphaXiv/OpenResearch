use std::path::{Path, PathBuf};

use crate::git::Repo;
use system::error::{anyhow, Error, Result};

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

    fn files(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let resources = self
            .resources
            .iter()
            .map(|resource| (resource.path, resource.content));
        std::iter::once(("SKILL.md", self.content)).chain(resources)
    }
}

pub static BUNDLED: &[AgentSkill] = include!(concat!(env!("OUT_DIR"), "/agent_skills.rs"));

pub fn find(name: &str) -> Option<&'static AgentSkill> {
    let want = name.trim();
    BUNDLED
        .iter()
        .find(|s| s.name == want || s.name.strip_prefix("orx-") == Some(want))
}

pub fn find_resource(path: &str) -> Option<(&'static AgentSkill, &'static AgentSkillResource)> {
    let (skill_name, requested) = path.trim().split_once('/')?;
    let skill = find(skill_name)?;
    let exact = requested.trim();
    let shorthand = format!("references/{exact}.md");
    skill
        .resources
        .iter()
        .find(|resource| resource.path == exact || resource.path == shorthand)
        .map(|resource| (skill, resource))
}

pub fn install(worktree: &Path, skills_dir: &str) -> Result<()> {
    let base = worktree.join(skills_dir);
    remove_skills_no_longer_shipped(worktree, &base)?;
    for skill in BUNDLED {
        let dir = base.join(skill.name);
        let current = skill.files().all(|(path, content)| {
            std::fs::read(dir.join(path)).is_ok_and(|found| found == content.as_bytes())
        });
        if current
            && super::uploaded::tally(&dir, skill.resources.len() as u64 + 1, u64::MAX).is_some()
        {
            continue;
        }

        remove_dir(&dir)?;
        for (path, content) in skill.files() {
            let file = dir.join(path);
            let parent = file
                .parent()
                .ok_or_else(|| anyhow!("Invalid skill resource path {path}"))?;
            std::fs::create_dir_all(parent)
                .map_err(|e| anyhow!("Could not create {}: {}", parent.display(), e))?;
            std::fs::write(&file, content)
                .map_err(|e| anyhow!("Could not write {}: {}", file.display(), e))?;
        }
    }
    Ok(())
}

fn remove_skills_no_longer_shipped(worktree: &Path, base: &Path) -> Result<()> {
    for dir in orx_skill_dirs(base)? {
        if is_shipped(&dir) || is_users_own(worktree, &dir)? {
            continue;
        }
        remove_dir(&dir)?;
    }
    Ok(())
}

fn is_shipped(dir: &Path) -> bool {
    BUNDLED.iter().any(|skill| dir.ends_with(skill.name))
}

fn is_users_own(worktree: &Path, dir: &Path) -> Result<bool> {
    let dir = system::paths::canonicalize(dir)?;
    let worktree = system::paths::canonicalize(worktree)?;
    let Ok(path) = dir.strip_prefix(&worktree) else {
        return Ok(true);
    };
    Repo::open(&worktree).is_tracked(&path.to_string_lossy())
}

pub fn remove_global_copies() -> Vec<Error> {
    agents::all()
        .iter()
        .filter_map(|agent| agent.skills().roots.into_iter().next())
        .filter_map(|base| remove_copies_in(&base).err())
        .collect()
}

fn remove_copies_in(base: &Path) -> Result<()> {
    let copies = orx_skill_dirs(base)?;
    if copies.iter().any(|dir| is_shipped(dir)) {
        for dir in copies {
            remove_dir(&dir)?;
        }
    }
    Ok(())
}

fn orx_skill_dirs(base: &Path) -> Result<Vec<PathBuf>> {
    let unreadable = |error| anyhow!("Could not read {}: {error}", base.display());
    let entries = match std::fs::read_dir(base) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(unreadable(error)),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(unreadable)?;
        let is_dir = entry.file_type().map_err(unreadable)?.is_dir();
        if is_dir && entry.file_name().to_string_lossy().starts_with("orx-") {
            dirs.push(entry.path());
        }
    }
    Ok(dirs)
}

fn remove_dir(dir: &Path) -> Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(anyhow!("Could not remove {}: {}", dir.display(), error)),
    }
}
