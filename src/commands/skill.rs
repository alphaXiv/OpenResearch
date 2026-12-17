use projects::agent_skills;
use system::error::{anyhow, Result};

pub(crate) const SKILL_MD: &str = include_str!("../../SKILL.md");

fn capture_invocation(skill: &str) {
    let harness = system::session::launching_chat_harness();
    account::telemetry::capture_skill_invoked(skill, "orx_skill", harness.as_deref());
}

pub async fn run(args: crate::SkillArgs) -> Result<()> {
    if let Some(path) = args.path {
        if let Some(skill) = agent_skills::find(&path) {
            println!("{}", skill.content.trim_end());
            capture_invocation(skill.name);
            return Ok(());
        }
        if let Some((skill, resource)) = agent_skills::find_resource(&path) {
            println!("{}", resource.content.trim_end());
            capture_invocation(skill.name);
            return Ok(());
        }
        let available = agent_skills::BUNDLED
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
    for s in agent_skills::BUNDLED {
        println!("  {:<20} {}", s.name, s.description());
    }

    capture_invocation("overview");

    Ok(())
}
