use std::path::{Path, PathBuf};

use serde_json::Value;

pub static OPENCODE_IN_USE: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

pub(crate) const AGENTS: &[(&str, &str, &str)] = &[
    ("dsh", "registry.npmjs.org", "@deepseek-ai/dsh"),
    ("mcode", "registry.npmjs.org", "@minimax-ai/code"),
    ("pi-acp", "registry.npmjs.org", "pi-acp"),
    (
        "pi",
        "registry.npmjs.org",
        "@earendil-works/pi-coding-agent",
    ),
    ("zcode-acp-server", "registry.npmjs.org", "zcode-acp-server"),
    ("kimi", "code.kimi.com", ""),
    ("grok", "storage.googleapis.com", ""),
    ("devin", "static.devin.ai", ""),
    ("omp", "build.stencil.so", ""),
    ("fx", "releases.fx.sh", ""),
    ("cursor", "downloads.cursor.com", ""),
    (
        "antigravity",
        "antigravity-cli-auto-updater-974169037036.us-central1.run.app",
        "",
    ),
    ("node", "nodejs.org", ""),
];

pub fn source(harness: &str) -> Option<&'static str> {
    match harness {
        "claude-code" => Some("downloads.claude.ai"),
        "codex" => Some("releases.openai.com"),
        "opencode" => Some("registry.npmjs.org"),
        other => AGENTS
            .iter()
            .find(|(id, _, _)| *id == other)
            .map(|(_, host, _)| *host),
    }
}

pub(crate) fn root() -> PathBuf {
    system::config::cache_root().join("managed-agents")
}

pub(crate) fn package(harness: &str) -> Option<&'static str> {
    AGENTS
        .iter()
        .find(|(id, _, _)| *id == harness)
        .map(|(_, _, package)| *package)
        .filter(|package| !package.is_empty())
}

pub(crate) fn executable(harness: &str, release: &Path) -> PathBuf {
    let exe = |name: &str| format!("{name}{}", std::env::consts::EXE_SUFFIX);
    match harness {
        "codex" => release.join("bin").join(exe("codex")),
        "opencode" => release.join(exe("opencode")),
        "claude-code" => release.join(exe("claude")),
        other => catalog_executable(other, release),
    }
}

pub fn installed(harness: &str) -> Option<(PathBuf, semver::Version)> {
    source(harness)?;
    std::fs::read_dir(root().join(harness))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = semver::Version::parse(entry.file_name().to_str()?).ok()?;
            if harness == "opencode" && version.major != 2 {
                return None;
            }
            let bin = executable(harness, &entry.path());
            bin.is_file().then_some((bin, version))
        })
        .max_by(|a, b| a.1.cmp(&b.1))
}

pub fn version_of(bin: &Path) -> Option<semver::Version> {
    let root = root();
    let canonical = system::paths::canonicalize(&root).ok();
    let relative = bin
        .strip_prefix(&root)
        .ok()
        .or_else(|| bin.strip_prefix(canonical.as_ref()?).ok())?;
    let mut parts = relative.components();
    let harness = parts.next()?.as_os_str().to_str()?;
    let release = parts.next()?.as_os_str().to_str()?;
    let version = semver::Version::parse(release).ok()?;
    let expected = executable(harness, &root.join(harness).join(release));
    (source(harness).is_some() && relative == expected.strip_prefix(&root).ok()?).then_some(version)
}

pub fn parse(line: &str) -> Option<semver::Version> {
    line.split_whitespace()
        .find_map(|token| catalog_version(token.rsplit('/').next()?))
}

fn catalog_version(token: &str) -> Option<semver::Version> {
    semver::Version::parse(token.trim_start_matches('v'))
        .ok()
        .or_else(|| {
            let (date, suffix) = token.split_once('-')?;
            let parts = date
                .split('.')
                .map(str::parse::<u64>)
                .collect::<std::result::Result<Vec<_>, _>>()
                .ok()?;
            (parts.len() == 3)
                .then(|| {
                    semver::Version::parse(&format!(
                        "{}.{}.{}-{suffix}",
                        parts[0], parts[1], parts[2]
                    ))
                    .ok()
                })
                .flatten()
        })
}

fn catalog_executable(harness: &str, release: &Path) -> PathBuf {
    if package(harness).is_some() {
        let directory = release.join("node_modules").join(package(harness).unwrap());
        let entry = std::fs::read(directory.join("package.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|metadata| {
                metadata["bin"]
                    .as_str()
                    .or_else(|| metadata["bin"][harness].as_str())
                    .map(str::to_owned)
            });
        return directory.join(entry.unwrap_or_else(|| "missing-entry".into()));
    }
    match harness {
        "node" if cfg!(windows) => release.join("node.exe"),
        "node" => release.join("bin/node"),
        "devin" => release
            .join("bin")
            .join(format!("devin{}", std::env::consts::EXE_SUFFIX)),
        "cursor" => release.join(if cfg!(windows) {
            "cursor-agent.cmd"
        } else {
            "cursor-agent"
        }),
        "antigravity" => release.join(format!("agy{}", std::env::consts::EXE_SUFFIX)),
        _ => release.join(format!("{harness}{}", std::env::consts::EXE_SUFFIX)),
    }
}

pub fn preferred(harness: &str, own: Option<PathBuf>) -> Option<PathBuf> {
    crate::detect::selected_bin(harness, own.into_iter().collect())
}

pub fn node() -> Option<PathBuf> {
    installed("node").map(|(bin, _)| bin)
}

pub fn command(bin: &Path) -> tokio::process::Command {
    let mut command = if version_of(bin).is_some()
        && bin.components().any(|c| c.as_os_str() == "node_modules")
    {
        let mut cmd =
            system::process::tokio_command(node().unwrap_or_else(|| root().join("missing-node")));
        cmd.arg(bin);
        cmd
    } else {
        system::process::tokio_command(bin)
    };
    super::prepare_env(&mut command);
    environment(&mut command, bin);
    command
}

pub fn environment(command: &mut tokio::process::Command, bin: &Path) {
    if version_of(bin).is_none() {
        return;
    }
    let mut paths = Vec::new();
    if let Some(node) = node() {
        paths.extend(node.parent().map(Path::to_path_buf));
    }
    if let Some(root) = bin
        .ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "node_modules"))
    {
        paths.push(root.join(".bin"));
    } else {
        paths.extend(bin.parent().map(Path::to_path_buf));
    }
    if let Some((pi, _)) = installed("pi") {
        if let Some(modules) = pi
            .ancestors()
            .find(|path| path.file_name().is_some_and(|name| name == "node_modules"))
        {
            paths.push(modules.join(".bin"));
        }
    }
    let prepared = command
        .as_std()
        .get_envs()
        .find(|(name, _)| *name == "PATH")
        .and_then(|(_, value)| value.map(ToOwned::to_owned))
        .or_else(|| system::shell_env::var("PATH"));
    if let Some(path) = prepared {
        paths.extend(std::env::split_paths(&path));
    }
    if let Ok(path) = std::env::join_paths(paths) {
        command.env("PATH", path);
    }
    command.env_remove("NODE_OPTIONS").env_remove("NODE_PATH");
}
