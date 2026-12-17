use projects::agent_skills::{self, SkillSet};
use system::error::{anyhow, Result};

pub(crate) const SKILL_MD: &str = include_str!("../../SKILL.md");

fn current_skill_set() -> SkillSet {
    if system::shell_env::in_local_session() {
        SkillSet::Local
    } else {
        SkillSet::Full
    }
}

fn capture_invocation(skill: &str) {
    let harness = system::shell_env::launching_chat_harness();
    account::telemetry::capture(account::telemetry::Event::SkillInvoked {
        skill,
        source: "orx_skill",
        harness: harness.as_deref(),
    });
}

pub async fn run(args: crate::SkillArgs) -> Result<()> {
    if let Some(path) = args.path {
        if let Some(skill) = agent_skills::find(&path, current_skill_set()) {
            println!("{}", skill.content.trim_end());
            capture_invocation(skill.name);
            return Ok(());
        }
        if let Some((skill, resource)) = agent_skills::find_resource(&path, current_skill_set()) {
            println!("{}", resource.content.trim_end());
            capture_invocation(skill.name);
            return Ok(());
        }
        let available = agent_skills::skills(current_skill_set())
            .iter()
            .map(|skill| skill.name)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(anyhow!(
            "Unknown bundled skill or resource {path:?}. Available skills: {available}"
        ));
    }

    println!("{SKILL_MD}");

    println!("\nBundled modules (orx skill <name>):");
    for s in agent_skills::skills(current_skill_set()) {
        println!("  {:<20} {}", s.name, s.description());
    }

    capture_invocation("overview");

    Ok(())
}
