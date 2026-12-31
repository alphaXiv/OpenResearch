use super::discover::{is_desktop_app_path, RemoteOrx};
use super::{Laptop, DASHBOARD_PROTOCOL};
use crate::host::HostDescriptor;
use system::error::{Context, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Build {
    Same,
    Older,
    Newer,
}

pub(super) fn compatible(build: Build, protocol: Option<u32>) -> bool {
    match protocol {
        Some(protocol) => protocol == DASHBOARD_PROTOCOL,
        None => build == Build::Same,
    }
}

pub(super) fn compare_build(laptop: &dyn Laptop, version: &str, build_id: Option<&str>) -> Build {
    let ours = laptop.build_id();
    let theirs = build_id.unwrap_or(version);
    if theirs == ours {
        return Build::Same;
    }
    let newer = semver::Version::parse(version)
        .is_ok_and(|version| laptop.build_is_newer((&version, theirs)));
    if newer {
        Build::Newer
    } else {
        Build::Older
    }
}

pub fn updates_itself(host: &str, binary: &str) -> bool {
    keeps_matched(host) && !is_desktop_app_path(binary)
}

pub(super) fn keeps_matched(host: &str) -> bool {
    match system::settings::read() {
        Ok(settings) => settings.matched_remotes.iter().any(|saved| saved == host),
        Err(error) => {
            eprintln!("orx up: not updating {host} to match: {error:#}");
            false
        }
    }
}

pub fn set_keeps_matched(host: &str, keep: bool) -> Result<()> {
    system::settings::update(|settings| {
        settings.matched_remotes.retain(|saved| saved != host);
        if keep {
            settings.matched_remotes.push(host.to_string());
        }
    })
    .with_context(|| format!("Could not save whether to keep '{host}' on this computer's version"))
}

pub fn laptop_outdated(
    laptop: &dyn Laptop,
    host: &str,
    build_id: Option<&str>,
    version: &str,
) -> String {
    format!(
        "'{host}' runs OpenResearch {}, newer than this computer's {}. Update OpenResearch on this computer, then reconnect.",
        build_id.unwrap_or(version),
        laptop.build_id()
    )
}

fn parse_canary_id(id: &str) -> Option<(u32, u64)> {
    let (date, sequence) = id.strip_prefix("canary-")?.split_once('.')?;
    if date.len() != 8
        || !date.bytes().all(|byte| byte.is_ascii_digit())
        || sequence.starts_with('0')
    {
        return None;
    }
    Some((date.parse().ok()?, sequence.parse().ok()?))
}

pub(super) fn candidate_is_newer(candidate: &RemoteOrx, running: &HostDescriptor) -> bool {
    if candidate.version == running.version && candidate.build_id == running.build_id {
        return false;
    }
    match (
        candidate.build_id.as_deref().and_then(parse_canary_id),
        running.build_id.as_deref().and_then(parse_canary_id),
    ) {
        (Some(cand), Some(run)) => cand > run,
        (cand, run) => match (
            semver::Version::parse(&candidate.version),
            semver::Version::parse(&running.version),
        ) {
            (Ok(cand_v), Ok(run_v)) => {
                cand_v > run_v || (cand_v == run_v && cand.is_some() && run.is_none())
            }
            _ => false,
        },
    }
}

#[derive(Debug)]
pub(super) struct RemoteNewer(pub(super) String);

impl std::fmt::Display for RemoteNewer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RemoteNewer {}
