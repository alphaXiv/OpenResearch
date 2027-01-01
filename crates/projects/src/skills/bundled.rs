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

    fn files(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let resources = self
            .resources
            .iter()
            .map(|resource| (resource.path, resource.content));
        std::iter::once(("SKILL.md", self.content)).chain(resources)
    }
}

pub static BUNDLED: &[AgentSkill] = include!(concat!(env!("OUT_DIR"), "/agent_skills.rs"));

const SKILLS_WRITTEN_BEFORE_MANIFEST: &[&str] = &[
    "orx-lit",
    "orx-compute-k8s",
    "orx-evidence",
    "orx-logs",
    "orx-instances",
    "orx-agent-delegation",
    "orx-create",
    "orx-experiment-tree",
    "orx-results",
    "orx-compute",
    "orx-customize",
    "orx-experiment-runs",
    "orx-feedback",
    "orx-figures",
    "orx-git",
    "orx-lit-review",
    "orx-paper",
    "orx-project-admin",
    "orx-python-env",
    "orx-reports",
    "orx-swarm",
    "orx-swarm-director",
];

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

const SHIPPED_MANIFEST: &str = ".orx-shipped-skills";

pub fn install(base: &Path) -> Result<()> {
    remove_skills_no_longer_shipped(base)?;
    record_shipped_skills(base)?;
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

        remove_skill_dir(&dir)?;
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

fn remove_skills_no_longer_shipped(base: &Path) -> Result<()> {
    let written = match super::uploaded::recorded_skills(base, SHIPPED_MANIFEST)? {
        Some(recorded) => recorded,
        None => SKILLS_WRITTEN_BEFORE_MANIFEST
            .iter()
            .map(|name| String::from(*name))
            .collect(),
    };
    for name in written {
        let still_shipped = BUNDLED.iter().any(|skill| skill.name == name);
        if name.starts_with("orx-") && !still_shipped {
            remove_skill_dir(&base.join(name))?;
        }
    }
    Ok(())
}

fn record_shipped_skills(base: &Path) -> Result<()> {
    let names: Vec<&str> = BUNDLED.iter().map(|skill| skill.name).collect();
    let names = names.join("\n");
    let manifest = base.join(SHIPPED_MANIFEST);
    if std::fs::read_to_string(&manifest).is_ok_and(|recorded| recorded == names) {
        return Ok(());
    }
    std::fs::create_dir_all(base)
        .map_err(|e| anyhow!("Could not create {}: {}", base.display(), e))?;
    system::paths::atomic_write_with_mode(&manifest, names.as_bytes(), None)
        .map_err(|e| anyhow!("Could not write {}: {}", manifest.display(), e))
}

fn remove_skill_dir(dir: &Path) -> Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(anyhow!("Could not remove {}: {}", dir.display(), error)),
    }
}
