use std::path::{Path, PathBuf};

use tokio::fs;

use crate::local::harness::{registry, Harness};
use system::error::{anyhow, Result};

fn installable() -> Vec<Box<dyn Harness>> {
    registry()
        .into_iter()
        .filter(|h| h.skill_target().is_some())
        .collect()
}

async fn write_shim(harness: &dyn Harness) -> Result<Vec<PathBuf>> {
    let primary = harness
        .skill_target()
        .ok_or_else(|| anyhow!("{} has no installable skill", harness.name()))?;
    let shim = harness
        .skill_shim()
        .ok_or_else(|| anyhow!("{} has no skill shim", harness.name()))?;
    let mut written = Vec::new();
    for (path, contents) in std::iter::once((primary, shim)).chain(harness.extra_skill_targets()) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).await?;
        }
        fs::write(&path, contents).await?;
        written.push(path);
    }
    Ok(written)
}

pub(crate) async fn install_opencode_shim() -> Result<Vec<PathBuf>> {
    let harness = registry()
        .into_iter()
        .find(|h| h.id() == "opencode")
        .ok_or_else(|| anyhow!("opencode harness not registered"))?;
    write_shim(harness.as_ref()).await
}

pub async fn run(args: crate::InstallSkillsArgs) -> Result<()> {
    let all = installable();
    let targets: Vec<&dyn Harness> = match args.agent.as_deref() {
        Some("all") | Some("both") => all.iter().map(Box::as_ref).collect(),
        Some(name) => {
            let selected: Vec<&dyn Harness> = all
                .iter()
                .map(Box::as_ref)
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
            let present: Vec<&dyn Harness> = all
                .iter()
                .map(Box::as_ref)
                .filter(|h| h.is_installed_locally())
                .collect();
            if present.is_empty() {
                all.iter().map(Box::as_ref).collect()
            } else {
                present
            }
        }
    };

    for harness in targets {
        for path in write_shim(harness).await? {
            println!(
                "\u{2713} Installed {} skill \u{2192} {}",
                harness.name(),
                path.display()
            );
        }
        if args.full {
            for path in write_full_skills(harness).await? {
                println!(
                    "\u{2713} Installed {} skill \u{2192} {}",
                    harness.name(),
                    path.display()
                );
            }
        }
    }
    println!("\nYour agent will auto-load it, or you can invoke it with /orx.");
    Ok(())
}

fn global_skills_dir(harness: &dyn Harness) -> Option<PathBuf> {
    Some(harness.skill_target()?.parent()?.parent()?.to_path_buf())
}

async fn write_full_skills(harness: &dyn Harness) -> Result<Vec<PathBuf>> {
    use crate::local::agent_skills::SkillSet;

    let base = global_skills_dir(harness)
        .ok_or_else(|| anyhow!("{} has no global skills dir", harness.name()))?;
    write_skill_set(&base, SkillSet::Full).await
}

async fn write_skill_set(
    base: &Path,
    set: crate::local::agent_skills::SkillSet,
) -> Result<Vec<PathBuf>> {
    use crate::local::agent_skills::{skills, RETIRED_SKILL_NAMES};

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

fn matches_agent(harness: &dyn Harness, name: &str) -> bool {
    match harness.id() {
        "claude-code" => name == "claude" || name == "claude-code",
        "antigravity" => name == "antigravity" || name == "agy",
        id => id == name,
    }
}

fn tilde(path: &Path) -> String {
    let s = path.to_string_lossy();
    match system::config::home_dir() {
        Some(home) => match path.strip_prefix(&home) {
            Ok(rel) => format!("~/{}", rel.display()),
            Err(_) => s.into_owned(),
        },
        None => s.into_owned(),
    }
}

fn describe_targets(harnesses: &[&dyn Harness]) -> String {
    let width = harnesses.iter().map(|h| h.name().len()).max().unwrap_or(0);
    harnesses
        .iter()
        .flat_map(|h| {
            let primary = h.skill_target();
            let extras = h.extra_skill_targets();
            primary
                .into_iter()
                .chain(extras.into_iter().map(|(p, _)| p))
                .map(move |target| format!("  {:<width$} \u{2192} {}", h.name(), tilde(&target)))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub async fn offer_install_after_login() {
    use std::io::IsTerminal;

    let all = installable();
    let present: Vec<&dyn Harness> = all
        .iter()
        .map(Box::as_ref)
        .filter(|h| h.is_installed_locally())
        .collect();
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
                        harness.name(),
                        tilde(&path)
                    );
                }
            }
        }
    } else {
        println!("Skipped. You can install any time with: orx install-skills");
    }
}
