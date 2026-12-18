use std::path::Path;
use std::time::Duration;

use agents_shared::accounts::releases::{
    archive, field, get_json, platform, text, version, Format, Release,
};

use super::{catalog, node, package, product, NODE};
use system::error::{anyhow, bail, Context, Result};

pub fn key(harness: &str) -> String {
    agents_acp::presets()
        .into_iter()
        .find(|preset| preset.launch.id == harness)
        .map(|preset| preset.launch.executable)
        .unwrap_or_else(|| harness.to_string())
}

pub fn supported(harness: &str) -> bool {
    supported_on(&key(harness), std::env::consts::OS, std::env::consts::ARCH)
}

fn supported_on(harness: &str, os: &str, arch: &str) -> bool {
    matches!(os, "macos" | "linux" | "windows")
        && matches!(arch, "aarch64" | "x86_64")
        && product(harness)
            .and_then(|copy| copy.install)
            .is_none_or(|install| install.supported(os))
}

fn matches_engine(version: &semver::Version, range: &str) -> bool {
    range.split("||").any(|alternative| {
        let range = alternative.split_whitespace().collect::<Vec<_>>().join(",");
        semver::VersionReq::parse(&range).is_ok_and(|range| range.matches(version))
    })
}

fn checksum(text: &str, filename: &str) -> Result<String> {
    text.lines()
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let name = parts.next()?.trim_start_matches('*');
            (name == filename && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| hash.to_ascii_lowercase())
        })
        .ok_or_else(|| anyhow!("No SHA-256 published for {filename}."))
}

pub(super) async fn latest(client: &reqwest::Client, harness: &str) -> Result<Release> {
    if !supported(harness) {
        bail!("{harness} has no release for this platform.");
    }
    if let Some(package) = package(harness) {
        let metadata = get_json(
            client,
            &format!("https://registry.npmjs.org/{package}/latest"),
        )
        .await?;
        return Ok(Release {
            version: version(field(&metadata, "version")?)?,
            url: String::new(),
            sha256: String::new(),
            format: Format::Npm,
        });
    }
    if let Some(install) = product(harness).and_then(|copy| copy.install) {
        return install.latest(client).await;
    }
    if harness != NODE.key {
        bail!("Unknown managed agent {harness}.");
    }
    let (os, arch) = platform();
    let releases = get_json(client, "https://nodejs.org/dist/index.json").await?;
    let mut requirements = Vec::new();
    for package in catalog().filter_map(|copy| copy.package) {
        let metadata = get_json(
            client,
            &format!("https://registry.npmjs.org/{package}/latest"),
        )
        .await?;
        if let Some(engine) = metadata["engines"]["node"].as_str() {
            requirements.push(engine.to_string());
        }
    }
    let v = releases
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["lts"].is_string())
        .filter_map(|r| version(r["version"].as_str()?).ok())
        .filter(|v| requirements.iter().all(|range| matches_engine(v, range)))
        .max()
        .ok_or_else(|| {
            anyhow!(
                "No Node.js LTS release satisfies the agent runtimes: {}",
                requirements.join(", ")
            )
        })?;
    let node_os = if os == "win32" { "win" } else { os };
    let ext = if cfg!(windows) { "zip" } else { "tar.gz" };
    let file = format!("node-v{v}-{node_os}-{arch}.{ext}");
    let base = format!("https://nodejs.org/dist/v{v}");
    let hash = checksum(
        &text(client, &format!("{base}/SHASUMS256.txt")).await?,
        &file,
    )?;
    Ok(Release {
        version: v,
        url: format!("{base}/{file}"),
        sha256: hash,
        format: archive(),
    })
}

pub(super) async fn npm_install(
    harness: &str,
    release: &Release,
    into: &Path,
    progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<()> {
    let node = node().ok_or_else(|| anyhow!("orx's Node.js runtime is missing."))?;
    let runtime = if cfg!(windows) {
        node.parent().unwrap()
    } else {
        node.parent().unwrap().parent().unwrap()
    };
    let npm = runtime.join(if cfg!(windows) {
        "node_modules/npm/bin/npm-cli.js"
    } else {
        "lib/node_modules/npm/bin/npm-cli.js"
    });
    let mut command = system::process::tokio_command(&node);
    agents_shared::prepare_env(&mut command);
    let path = std::env::join_paths(
        std::iter::once(node.parent().unwrap().to_path_buf()).chain(
            system::shell_env::var("PATH")
                .into_iter()
                .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>()),
        ),
    )?;
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("npm_config_")
        {
            command.env_remove(name);
        }
    }
    let home = into.join("install-home");
    tokio::fs::create_dir_all(&home).await?;
    command
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env_remove("NODE_AUTH_TOKEN");
    let config = into.join("npmrc");
    tokio::fs::write(&config, "").await?;
    let global_config = into.join("global-npmrc");
    tokio::fs::write(&global_config, "").await?;
    command
        .arg(npm)
        .args([
            "install",
            "--global=false",
            "--no-audit",
            "--no-fund",
            "--engine-strict",
            "--registry=https://registry.npmjs.org",
        ])
        .arg("--prefix")
        .arg(into)
        .arg(format!("{}@{}", package(harness).unwrap(), release.version))
        .env("PATH", path)
        .env("NPM_CONFIG_USERCONFIG", &config)
        .env("NPM_CONFIG_GLOBALCONFIG", &global_config)
        .env("NPM_CONFIG_CACHE", into.join("npm-cache"))
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .current_dir(into)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let install = tokio::time::timeout(Duration::from_secs(600), command.output());
    tokio::pin!(install);
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    let output = loop {
        tokio::select! {
            output = &mut install => break output.context("Agent package installation timed out")??,
            _ = interval.tick() => {
                let mut directories = vec![into.join("npm-cache/_cacache/content-v2")];
                let mut bytes = 0;
                while let Some(directory) = directories.pop() {
                    let Ok(mut entries) = tokio::fs::read_dir(directory).await else { continue };
                    while let Ok(Some(entry)) = entries.next_entry().await {
                        let Ok(metadata) = entry.metadata().await else { continue };
                        if metadata.is_dir() { directories.push(entry.path()); }
                        else if metadata.is_file() { bytes += metadata.len(); }
                    }
                }
                progress(bytes, None);
            }
        }
    };
    if !output.status.success() {
        bail!(
            "Agent package installation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let _ = tokio::fs::remove_dir_all(into.join("npm-cache")).await;
    let _ = tokio::fs::remove_dir_all(home).await;
    Ok(())
}
