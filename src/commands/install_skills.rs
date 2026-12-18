use std::path::{Path, PathBuf};

use tokio::fs;

use agents::all;
use agents::contract::Driver;
use system::error::{anyhow, Result};

fn installable() -> Vec<agents::AgentRef> {
    all()
        .into_iter()
        .filter(|h| h.skills().target.is_some())
        .collect()
}

fn present(all: &[agents::AgentRef]) -> Vec<&dyn Driver> {
    all.iter()
        .map(agents::AgentRef::as_ref)
        .filter(|h| h.skills().config_home.is_some_and(|home| home.exists()))
        .collect()
}

async fn write_shim(harness: &dyn Driver) -> Result<Vec<PathBuf>> {
    let skills = harness.skills();
    let primary = skills
        .target
        .ok_or_else(|| anyhow!("{} has no installable skill", harness.spec().name))?;
    let shim = harness
        .spec()
        .skill_shim
        .ok_or_else(|| anyhow!("{} has no skill shim", harness.spec().name))?;
    let mut written = Vec::new();
    for (path, contents) in std::iter::once((primary, shim)).chain(skills.extra_targets) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).await?;
        }
        fs::write(&path, contents).await?;
        written.push(path);
    }
    Ok(written)
}

pub async fn run(args: crate::InstallSkillsArgs) -> Result<()> {
    let all = installable();
    let targets: Vec<&dyn Driver> = match args.agent.as_deref() {
        Some("all") | Some("both") => all.iter().map(agents::AgentRef::as_ref).collect(),
        Some(name) => {
            let selected: Vec<&dyn Driver> = all
                .iter()
                .map(agents::AgentRef::as_ref)
                .filter(|h| matches_agent(*h, name))
                .collect();
            if selected.is_empty() {
                return Err(anyhow!(
                    "unknown agent '{name}' (expected: claude, codex, opencode, cursor, antigravity, or all)"
                ));
            }
            selected
        }
        None => {
            let present = present(&all);
            if present.is_empty() {
                all.iter().map(agents::AgentRef::as_ref).collect()
            } else {
                present
            }
        }
    };

    for harness in targets {
        for path in write_shim(harness).await? {
            println!(
                "\u{2713} Installed {} skill \u{2192} {}",
                harness.spec().name,
                path.display()
            );
        }
        if args.full {
            for path in write_full_skills(harness).await? {
                println!(
                    "\u{2713} Installed {} skill \u{2192} {}",
                    harness.spec().name,
                    path.display()
                );
            }
        }
    }
    println!("\nYour agent will auto-load it, or you can invoke it with /orx.");
    Ok(())
}

fn global_skills_dir(harness: &dyn Driver) -> Option<PathBuf> {
    Some(harness.skills().target?.parent()?.parent()?.to_path_buf())
}

async fn write_full_skills(harness: &dyn Driver) -> Result<Vec<PathBuf>> {
    use projects::skills::SkillSet;

    let base = global_skills_dir(harness)
        .ok_or_else(|| anyhow!("{} has no global skills dir", harness.spec().name))?;
    write_skill_set(&base, SkillSet::Full).await
}

async fn write_skill_set(base: &Path, set: projects::skills::SkillSet) -> Result<Vec<PathBuf>> {
    use projects::skills::{bundled as skills, RETIRED_SKILL_NAMES};

    for name in RETIRED_SKILL_NAMES {
        match fs::remove_dir_all(base.join(name)).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut written = Vec::new();
    for skill in skills(set) {
        let dir = base.join(skill.name);
        match fs::remove_dir_all(&dir).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        fs::create_dir_all(&dir).await?;
        let path = dir.join("SKILL.md");
        fs::write(&path, skill.content).await?;
        for resource in skill.resources {
            let resource_path = dir.join(resource.path);
            let parent = resource_path
                .parent()
                .ok_or_else(|| anyhow!("invalid skill resource path {}", resource.path))?;
            fs::create_dir_all(parent).await?;
            fs::write(&resource_path, resource.content).await?;
        }
        written.push(path);
    }
    Ok(written)
}

fn matches_agent(harness: &dyn Driver, name: &str) -> bool {
    let spec = harness.spec();
    name.parse().is_ok_and(|id: agents::Harness| id == spec.id) || spec.aliases.contains(&name)
}

fn tilde(path: &Path) -> String {
    let s = path.to_string_lossy();
    match system::paths::home_dir() {
        Some(home) => match path.strip_prefix(&home) {
            Ok(rel) => format!("~/{}", rel.display()),
            Err(_) => s.into_owned(),
        },
        None => s.into_owned(),
    }
}

fn describe_targets(harnesses: &[&dyn Driver]) -> String {
    let width = harnesses
        .iter()
        .map(|h| h.spec().name.len())
        .max()
        .unwrap_or(0);
    harnesses
        .iter()
        .flat_map(|h| {
            let skills = h.skills();
            skills
                .target
                .into_iter()
                .chain(skills.extra_targets.into_iter().map(|(p, _)| p))
                .map(move |target| {
                    format!("  {:<width$} \u{2192} {}", h.spec().name, tilde(&target))
                })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub async fn offer_install_after_login() {
    use std::io::IsTerminal;

    let all = installable();
    let present = present(&all);
    if present.is_empty() || !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return;
    }

    println!(
        "\norx ships one agent skill: a small file teaching your coding agent to run\n\
         `orx skill` for the bundled guide. It can be installed now ({} file{}) for the\n\
         agent{} detected on this machine:",
        present.len(),
        if present.len() == 1 { "" } else { "s" },
        if present.len() == 1 { "" } else { "s" },
    );
    println!("{}", describe_targets(&present));
    print!("Install? [Y/n] ");
    let _ = std::io::Write::flush(&mut std::io::stdout());

    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return;
    }
    if matches!(answer.trim().to_lowercase().as_str(), "" | "y" | "yes") {
        for harness in present {
            if let Ok(paths) = write_shim(harness).await {
                for path in paths {
                    println!(
                        "\u{2713} Installed {} skill \u{2192} {}",
                        harness.spec().name,
                        tilde(&path)
                    );
                }
            }
        }
    } else {
        println!("Skipped. You can install any time with: orx install-skills");
    }
}
