use std::path::{Path, PathBuf};

use serde_json::Value;

pub struct ManagedCopy {
    pub key: &'static str,
    pub source: &'static str,
    pub package: Option<&'static str>,
    pub executable: Option<fn(&Path) -> PathBuf>,
    pub major: Option<u64>,
    pub runtime: Option<&'static str>,
    pub install: Option<&'static dyn super::releases::Install>,
}

pub type Copies = fn(&str) -> Option<&'static ManagedCopy>;

pub static NODE: ManagedCopy = ManagedCopy {
    key: "node",
    source: "nodejs.org",
    package: None,
    executable: Some(|release| {
        if cfg!(windows) {
            release.join("node.exe")
        } else {
            release.join("bin/node")
        }
    }),
    major: None,
    runtime: None,
    install: None,
};

pub fn root() -> PathBuf {
    system::paths::cache_root().join("managed-agents")
}

pub fn executable(copy: &ManagedCopy, release: &Path) -> PathBuf {
    if let Some(package) = copy.package {
        let directory = release.join("node_modules").join(package);
        let entry = std::fs::read(directory.join("package.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|metadata| {
                metadata["bin"]
                    .as_str()
                    .or_else(|| metadata["bin"][copy.key].as_str())
                    .map(str::to_owned)
            });
        return directory.join(entry.unwrap_or_else(|| "missing-entry".into()));
    }
    match copy.executable {
        Some(executable) => executable(release),
        None => release.join(format!("{}{}", copy.key, std::env::consts::EXE_SUFFIX)),
    }
}

pub fn installed(copy: &ManagedCopy) -> Option<(PathBuf, semver::Version)> {
    std::fs::read_dir(root().join(copy.key))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = semver::Version::parse(entry.file_name().to_str()?).ok()?;
            if copy.major.is_some_and(|major| version.major != major) {
                return None;
            }
            let bin = executable(copy, &entry.path());
            bin.is_file().then_some((bin, version))
        })
        .max_by(|a, b| a.1.cmp(&b.1))
}

pub fn key_of(bin: &Path) -> Option<String> {
    Some(
        released(bin)?
            .components()
            .next()?
            .as_os_str()
            .to_str()?
            .to_owned(),
    )
}

fn released(bin: &Path) -> Option<PathBuf> {
    let root = root();
    let canonical = system::paths::canonicalize(&root).ok();
    bin.strip_prefix(&root)
        .ok()
        .or_else(|| bin.strip_prefix(canonical.as_ref()?).ok())
        .map(Path::to_path_buf)
}

pub fn version_of(copy: &ManagedCopy, bin: &Path) -> Option<semver::Version> {
    let root = root();
    let relative = released(bin)?;
    let mut parts = relative.components();
    let key = parts.next()?.as_os_str().to_str()?;
    let release = parts.next()?.as_os_str().to_str()?;
    let version = semver::Version::parse(release).ok()?;
    let expected = executable(copy, &root.join(key).join(release));
    (key == copy.key && relative == expected.strip_prefix(&root).ok()?).then_some(version)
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

pub fn preferred(key: &str, copy: Option<&ManagedCopy>, own: Option<PathBuf>) -> Option<PathBuf> {
    crate::detect::selected_bin(key, copy, own.into_iter().collect())
}

pub fn node() -> Option<PathBuf> {
    installed(&NODE).map(|(bin, _)| bin)
}
