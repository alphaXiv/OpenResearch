use std::path::{Path, PathBuf};

use crate::local::harness::Harness;
use crate::local::hooks::{Hooks, SkillAgent};

pub(crate) struct Orx;

struct Agent(Box<dyn Harness>);

impl SkillAgent for Agent {
    fn id(&self) -> &str {
        self.0.id()
    }

    fn name(&self) -> &str {
        self.0.name()
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        self.0.session_skills_dir()
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        self.0.native_skill_roots()
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        self.0.plugin_skills_dirs()
    }
}

impl Hooks for Orx {
    fn demo_slug(&self) -> &'static str {
        crate::local::demo::PROJECT_SLUG
    }

    fn demo_origin(&self, owner: &str, repo: &str) -> Option<PathBuf> {
        crate::local::demo::installed_origin(owner, repo)
    }

    fn demo_start_ref(&self, owner: &str, repo: &str, session_id: &str) -> Option<&'static str> {
        crate::local::demo::session_start_ref(owner, repo, session_id)
    }

    fn relocate_agent_sessions(&self, from: &Path, to: &Path) {
        use crate::local::native_store::{opencode_db, opencode_relocation, NativeStore};
        for database in [
            opencode_db(NativeStore::Isolated),
            opencode_db(NativeStore::Legacy),
        ] {
            let relocated = opencode_relocation(&database, |path| {
                path.strip_prefix(from)
                    .map(|rest| to.join(rest))
                    .unwrap_or_else(|_| path.to_path_buf())
            })
            .and_then(|changes| {
                changes.map_or(
                    Ok(()),
                    crate::local::native_store::OpenCodeRelocation::apply,
                )
            });
            if let Err(error) = relocated {
                eprintln!(
                    "orx: {} still names {} for this chat: {error}",
                    database.display(),
                    from.display()
                );
            }
        }
    }

    fn skill_agents(&self) -> Vec<Box<dyn SkillAgent>> {
        crate::local::harness::registry()
            .into_iter()
            .map(|harness| Box::new(Agent(harness)) as Box<dyn SkillAgent>)
            .collect()
    }

    fn chat_skill_agent(&self, id: &str) -> Option<Box<dyn SkillAgent>> {
        crate::local::harness::chat_harness(id)
            .map(|harness| Box::new(Agent(harness)) as Box<dyn SkillAgent>)
    }
}
