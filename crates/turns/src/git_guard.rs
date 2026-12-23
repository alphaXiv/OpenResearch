use std::path::{Path, PathBuf};

use system::error::{anyhow, Context as _, Result};

const HOOK: &str = include_str!("git_guard.sh");
const HOOKS_DIR: &str = "git-guard";
const REPO_ENV: &str = "ORX_GIT_GUARD_REPO";
const COUNT_ENV: &str = "GIT_CONFIG_COUNT";
const OLDEST_GIT: (u32, u32) = (2, 31);

const HOOKS: [&str; 17] = [
    "applypatch-msg",
    "commit-msg",
    "post-applypatch",
    "post-checkout",
    "post-commit",
    "post-index-change",
    "post-merge",
    "post-rewrite",
    "pre-applypatch",
    "pre-auto-gc",
    "pre-commit",
    "pre-merge-commit",
    "pre-push",
    "pre-rebase",
    "prepare-commit-msg",
    "reference-transaction",
    "sendemail-validate",
];

pub(crate) fn unavailable() -> Option<String> {
    let reason = match system::git::run(None, &["--version"]) {
        Ok(version) if parse_version(&version).is_some_and(|found| found >= OLDEST_GIT) => {
            return None
        }
        Ok(version) => format!(
            "Git {} is installed now.",
            version.trim_start_matches("git version ")
        ),
        Err(error) => format!("OpenResearch couldn't check the installed version: {error}"),
    };
    let (major, minor) = OLDEST_GIT;
    Some(format!(
        "The agent can rewrite this project's Git history, which can lose commits your runs used. Install Git {major}.{minor} or newer to prevent this. {reason}"
    ))
}

fn parse_version(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.strip_prefix("git version ")?.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

pub(crate) fn install(command: &mut std::process::Command, repo: &Path) -> Result<()> {
    if unavailable().is_some() {
        return Ok(());
    }
    let common = system::git::run(
        Some(repo),
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let hooks = write_hooks()?;
    let inherited = command
        .get_envs()
        .find(|(key, _)| *key == COUNT_ENV)
        .map_or_else(
            || std::env::var_os(COUNT_ENV),
            |(_, value)| value.map(ToOwned::to_owned),
        )
        .filter(|count| !count.is_empty());
    let index: usize = match inherited {
        Some(count) => count
            .to_str()
            .and_then(|count| count.parse().ok())
            .ok_or_else(|| anyhow!("{COUNT_ENV} is {count:?}, which is not a number"))?,
        None => 0,
    };
    command
        .env(COUNT_ENV, (index + 1).to_string())
        .env(format!("GIT_CONFIG_KEY_{index}"), "core.hooksPath")
        .env(format!("GIT_CONFIG_VALUE_{index}"), hooks)
        .env(REPO_ENV, common);
    Ok(())
}

fn write_hooks() -> Result<PathBuf> {
    let dir = system::paths::data_dir().join(HOOKS_DIR);
    std::fs::create_dir_all(&dir).with_context(|| format!("could not create {}", dir.display()))?;
    for name in HOOKS {
        let path = dir.join(name);
        if std::fs::read(&path).is_ok_and(|current| current == HOOK.as_bytes()) {
            continue;
        }
        system::paths::atomic_write_with_mode(&path, HOOK.as_bytes(), Some(0o555))
            .with_context(|| format!("could not write {}", path.display()))?;
    }
    Ok(if cfg!(windows) {
        dir.to_string_lossy().replace('\\', "/").into()
    } else {
        dir
    })
}
