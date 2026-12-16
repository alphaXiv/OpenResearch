use std::path::{Path, PathBuf};

use serde_json::Value;
use tokio::process::Command;

use crate::api::{AgentCaps, AgentSpec};
use crate::detect::resolve_symlinks;
use crate::options::{HarnessOptions, OptionChoice, PlanActivation};
use system::shell_env::installs;

pub(super) static SPEC: AgentSpec = AgentSpec {
    id: std::borrow::Cow::Borrowed("cursor"),
    name: std::borrow::Cow::Borrowed("Cursor"),
    caps: AgentCaps {
        steering: false,
        resume: true,
        compaction: true,
        one_shot_without_tools: false,
        one_shot_honours_model: true,
        forks_at_message: false,
        fresh_branches: false,
        requires_model: false,
        service_tiers: false,
        plan_reset: false,
        spells_variants: true,
    },
    options,
    session_skills_dir: SESSION_SKILLS_DIR,
    skill_shim: Some(crate::kit::CLAUDE_SKILL),
    login: Some(("agent login", &["login"])),
    update: Some(("agent update", &["update"])),
    plan_provider: None,
    profile_prefix: None,
    model_maker: None,
    aliases: &[],
    sign_in_hosts: &["cursor.com"],
    wait_limit_secs: None,
};

pub(super) const SESSION_SKILLS_DIR: &str = ".cursor/skills";

pub fn cursor_candidates() -> Vec<PathBuf> {
    let own = || {
        cfg!(windows)
            .then(system::config::data_local_dir)
            .flatten()
            .map(|dir| dir.join("cursor-agent"))
    };
    let cursor_agents = installs("cursor-agent", own());
    let agents = installs("agent", own());
    let canon = |dir: &Path| system::paths::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let homes: std::collections::HashSet<PathBuf> = cursor_agents
        .iter()
        .filter_map(|path| path.parent())
        .map(canon)
        .collect();
    cursor_agents
        .into_iter()
        .chain(agents.into_iter().filter(|path| {
            looks_like_cursor(path)
                && !path
                    .parent()
                    .map(canon)
                    .is_some_and(|dir| homes.contains(&dir))
        }))
        .map(resolve_symlinks)
        .collect()
}

pub fn find_cursor() -> Option<PathBuf> {
    crate::detect::selected_bin("cursor", cursor_candidates())
}

pub(super) async fn find_cursor_working() -> Option<(PathBuf, crate::detect::BinProbe)> {
    crate::detect::select_working("cursor", cursor_candidates(), None).await
}

fn looks_like_cursor(path: &Path) -> bool {
    let mentions_cursor = |p: &Path| p.to_string_lossy().to_ascii_lowercase().contains("cursor");
    mentions_cursor(path)
        || system::paths::canonicalize(path).is_ok_and(|real| mentions_cursor(&real))
}

pub(super) struct BundledLaunch {
    node: PathBuf,
    index: PathBuf,
    pub(super) version: Option<String>,
}

pub(super) fn bundled_launch(bin: &Path) -> Option<BundledLaunch> {
    if bin
        .extension()
        .and_then(|e| e.to_str())
        .is_none_or(|e| !e.eq_ignore_ascii_case("cmd"))
    {
        return None;
    }
    let dir = bin.parent()?;
    let node = dir.join("node.exe");
    let index = dir.join("index.js");
    if node.exists() && index.exists() {
        return Some(BundledLaunch {
            node,
            index,
            version: None,
        });
    }
    let best = std::fs::read_dir(dir.join("versions"))
        .ok()?
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            version_dir_key(&name).map(|key| (key, name, entry.path()))
        })
        .max_by_key(|(key, _, _)| *key)?;
    let node = best.2.join("node.exe");
    let index = best.2.join("index.js");
    (node.exists() && index.exists()).then_some(BundledLaunch {
        node,
        index,
        version: Some(best.1),
    })
}

fn version_dir_key(name: &str) -> Option<(u64, u64)> {
    let (head, hash) = name.rsplit_once('-')?;
    if hash.is_empty()
        || !hash
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return None;
    }
    let mut parts = head.split('-');
    let mut date = parts.next()?.split('.');
    let y: u64 = date.next()?.parse().ok()?;
    let m: u64 = date.next()?.parse().ok()?;
    let d: u64 = date.next()?.parse().ok()?;
    if date.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let time: u64 = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(h), Some(mi), Some(s), None) => format!("{h}{mi}{s}").parse().ok()?,
        (None, None, None, None) => 0,
        _ => return None,
    };
    Some((y * 10000 + m * 100 + d, time))
}

pub(super) fn cursor_command(bin: &Path) -> Command {
    if let Some(launch) = bundled_launch(bin) {
        let mut cmd = system::process::tokio_command(launch.node);
        cmd.arg(launch.index);
        if let Some(name) = bin.file_name() {
            cmd.env("CURSOR_INVOKED_AS", name);
        }
        if let Some(local) = system::config::data_local_dir() {
            cmd.env("NODE_COMPILE_CACHE", local.join("cursor-compile-cache"));
        }
        return cmd;
    }
    system::process::tokio_command(bin)
}

pub(super) fn cursor_configured_model(config: &Value) -> Option<String> {
    config["model"]["displayModelId"]
        .as_str()
        .filter(|model| crate::selection::concrete_model(model))
        .or_else(|| {
            config["model"]["modelId"]
                .as_str()
                .filter(|model| crate::selection::concrete_model(model))
        })
        .map(str::to_owned)
}

fn options() -> HarnessOptions {
    HarnessOptions::none().with_permission_choices(
        vec![
            OptionChoice::described("ask", "Ask", "Answer questions without changing files"),
            OptionChoice::described("auto", "Auto", "Allow commands unless explicitly denied"),
            OptionChoice::described(
                "full-access",
                "Full access",
                "Allow commands and disable the sandbox",
            ),
        ],
        "auto",
        PlanActivation::Command,
    )
}
