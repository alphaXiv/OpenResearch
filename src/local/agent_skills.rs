//! Native modular agent skills for `orx`.
//!
//! The monolithic `orx skill` overview (repo-root `SKILL.md`) is factored into a
//! handful of focused modules that live as complete skill packages in the repo
//! `agent-skills/` directory (`agent-skills/<name>/SKILL.md` plus optional
//! resources), readable as-is on GitHub, embedded in the binary, and installed
//! verbatim. Two consumers use them:
//!
//! * **Local `orx up` sessions** get the [`SkillSet::Local`] modules written as
//!   native `SKILL.md` skill dirs *into the session worktree* — fresh on every
//!   turn, right beside the playbook (see [`ensure_session_skills`]). The harness
//!   picks the skills subdir (`.claude/skills`, `.opencode/skills`,
//!   `.agents/skills`, `.cursor/skills`), so the session's own agent auto-discovers them and never
//!   sees drift.
//! * **`orx skill <name>`** resolves a bundled module (with or without the
//!   `orx-` prefix) and prints it; `<name>/<resource>` prints one of its bundled
//!   references. The no-arg overview lists the top-level set.
//!   `orx install-skills --full` writes the Full set into an agent's global
//!   skills dir.
//!
//! Every module has one canonical `SKILL.md`. The Local set omits onboarding
//! because a session already has a project; the Full set includes it. The
//! `orx-` prefix on every dir name makes modules unmistakable in a skill list.

use std::path::Path;

use crate::error::{anyhow, Result};

/// One file bundled inside a skill package, relative to the skill directory.
pub struct AgentSkillResource {
    pub path: &'static str,
    pub content: &'static str,
}

/// One embedded skill package: its complete `SKILL.md` and every other file in
/// its directory, loaded lazily by the agent.
pub struct AgentSkill {
    pub name: &'static str,
    pub content: &'static str,
    pub resources: &'static [AgentSkillResource],
}

impl AgentSkill {
    /// The frontmatter `description`: all a harness shows the agent until it loads the skill.
    pub fn description(&self) -> String {
        super::user_skills::parse_frontmatter(self.content)
            .map(|frontmatter| frontmatter.description)
            .unwrap_or_default()
    }
}

/// Every directory under `agent-skills/` with a `SKILL.md`, in name order.
static BUNDLED: &[AgentSkill] = include!(concat!(env!("OUT_DIR"), "/agent_skills.rs"));

pub const RETIRED_SKILL_NAMES: &[&str] = &[
    "orx-lit",
    "orx-compute-k8s",
    "orx-evidence",
    "orx-logs",
    "orx-instances",
];

/// Project onboarding, which a session that already has a project never needs.
const FULL_ONLY: &[&str] = &["orx-create"];

/// Which module set to serve. Both sets use the same canonical module bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillSet {
    /// Skills installed into an active `orx up` project session.
    Local,
    /// The complete set, including project onboarding guidance.
    Full,
}

/// The modules for a given set, in name order.
pub fn skills(set: SkillSet) -> Vec<&'static AgentSkill> {
    BUNDLED
        .iter()
        .filter(|skill| set == SkillSet::Full || !FULL_ONLY.contains(&skill.name))
        .collect()
}

/// Resolve a bundled skill by name within `set`, accepting both the public name
/// (`orx-compute`) and the bare form (`compute`). Returns `None` for an unknown
/// bundled name.
pub fn find(name: &str, set: SkillSet) -> Option<&'static AgentSkill> {
    let want = name.trim();
    skills(set)
        .into_iter()
        .find(|s| s.name == want || s.name.strip_prefix("orx-") == Some(want))
}

/// Resolve a lazily loaded skill resource. `compute/hf` is shorthand for
/// `compute/references/hf.md`; exact relative paths are also accepted.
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

/// Write the [`SkillSet::Local`] modules as `<worktree>/<skills_dir_rel>/<name>/SKILL.md`,
/// overwriting every file on every call (same freshness semantics as the
/// playbook — zero drift). Returns `Err` on the first write failure; the caller
/// treats it like a playbook-write error.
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
