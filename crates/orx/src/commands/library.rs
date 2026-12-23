use crate::{LibraryArgs, LibraryCommand};
use projects::skills;
use system::error::{anyhow, Result};

pub fn skills(args: LibraryArgs) -> Result<()> {
    let LibraryCommand::Add { path } = args.command;
    let bytes = std::fs::read(&path)?;
    let previous = skills::list();
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| anyhow!("provide a SKILL.md file or a skill ZIP"))?;
    let saved = skills::save(filename, &bytes)?;
    println!(
        "{}",
        serde_json::json!({
            "name": saved.name,
            "scope": "all projects in the active OpenResearch data directory",
            "replaced": previous.iter().any(|s| s.name == saved.name),
        })
    );
    Ok(())
}

pub fn templates(args: LibraryArgs) -> Result<()> {
    let LibraryCommand::Add { path } = args.command;
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| anyhow!("provide a .tex file or a template ZIP"))?;
    let bytes = std::fs::read(&path)?;
    let previous = skills::templates();
    let saved = skills::save_template(filename, &bytes)?;
    println!(
        "{}",
        serde_json::json!({
            "name": saved.name,
            "scope": "all projects in the active OpenResearch data directory",
            "replaced": previous.iter().any(|t| t.name == saved.name),
        })
    );
    Ok(())
}
