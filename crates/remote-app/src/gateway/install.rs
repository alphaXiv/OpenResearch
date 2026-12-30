use std::time::Duration;

use super::discover::{
    posix_join, posix_path_parent, probe_remote_orx_path, remote_orx_exec,
    remote_orx_rejection_error, validated_cargo_root, validated_storage_roots, RemoteInstallPaths,
    RemoteOrx, RemoteOrxProbe,
};
use super::session::{Record, Reply, Session};
use super::{Laptop, DASHBOARD_PROTOCOL};
use system::error::{anyhow, Context, Result};
use system::process::sh_quote;

pub(super) const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(super) async fn update_desktop_remote_orx(
    ssh: &mut Session,
    paths: &RemoteInstallPaths,
    verified_binary: &str,
    use_canary: bool,
) -> Result<(RemoteOrx, bool)> {
    let host = ssh.host.clone();
    let (data, cache) = validated_storage_roots(paths)?;
    let invoke = remote_orx_exec(verified_binary);
    let channel_flag = if use_canary { " --channel canary" } else { "" };
    let command = ssh.login(&format!(
        "export ORX_DATA_DIR={} ORX_CACHE_DIR={}; exec {invoke} update --require-dashboard-protocol {DASHBOARD_PROTOCOL}{channel_flag}",
        system::process::sh_quote(&data),
        system::process::sh_quote(&cache),
    ));
    let output = ssh.run(Record::Desktop, &command).await.map_err(|error| {
        let text = error.to_string();
        if text.contains("--require-dashboard-protocol") || text.contains("--channel") {
            anyhow!(
                "The installed OpenResearch desktop app on '{host}' is too old to verify \
                     protocol compatibility before updating. Update OpenResearch directly on \
                     '{host}', then reconnect."
            )
        } else {
            anyhow!("Could not update the OpenResearch desktop app on '{host}': {error}")
        }
    })?;
    let staged = output
        .stdout
        .contains("is ready. The running app installs it when it restarts.");
    match probe_remote_orx_path(ssh, verified_binary).await? {
        RemoteOrxProbe::Trusted(orx) => Ok((orx, staged)),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(&host, &rejection)),
        RemoteOrxProbe::Missing => Err(anyhow!(
            "The desktop app updater finished, but no working OpenResearch binary was found at {verified_binary} on '{host}'."
        )),
    }
}

pub(super) async fn install_remote_orx(
    laptop: &dyn Laptop,
    ssh: &mut Session,
    paths: &RemoteInstallPaths,
    installed: Option<&str>,
) -> Result<RemoteOrx> {
    let host = ssh.host.clone();
    validated_storage_roots(paths)?;
    static INSTALLER: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| {
        if cfg!(debug_assertions) {
            std::env::var("ORX_TEST_REMOTE_INSTALLER").ok()
        } else {
            None
        }
    });
    if INSTALLER.is_some()
        || laptop.build_channel() == "production" && laptop.canary_tag().is_none()
    {
        let cargo = sh_quote(&validated_cargo_root(&paths.binary)?);
        let url = INSTALLER.clone().unwrap_or_else(|| {
            format!(
                "{}/releases/download/v{}/openresearch-cli-installer.sh",
                laptop.repo_url(),
                env!("CARGO_PKG_VERSION")
            )
        });
        let command = ssh.login(&format!(
            "d=$(mktemp -d \"${{TMPDIR:-/tmp}}/orx-install.XXXXXXXX\") || {{ field install tmp; exit 0; }}; trap 'rm -rf \"$d\"' EXIT; \
             export CARGO_HOME={cargo}; \
             curl --proto '=https' --tlsv1.2 -fLsS -o \"$d/install.sh\" {} || {{ field install download; exit 0; }}; \
             [ -s \"$d/install.sh\" ] || {{ field install empty; exit 0; }}; \
             sh \"$d/install.sh\" >&2; s=$?; [ \"$s\" = 0 ] || {{ field install \"failed $s\"; exit 0; }}; field install ok",
            sh_quote(&url)
        ));
        let reply = ssh
            .run(Record::Install, &command)
            .await
            .map_err(|error| anyhow!("Could not install OpenResearch on '{host}': {error}"))?;
        let detail = reply.stderr.lines().next_back().unwrap_or_default();
        match reply.fields.get("install").map(String::as_str) {
            Some("ok") => {}
            Some("tmp") => return Err(anyhow!(
                "Couldn't create a temporary directory on '{host}' to download OpenResearch. \
                 Check that its temporary directory is writable and has free space, then try again."
            )),
            Some("download") => return Err(anyhow!(
                "'{host}' couldn't download {url}: {detail}. Check that '{host}' can reach github.com, then try again."
            )),
            Some("empty") => return Err(anyhow!(
                "'{host}' downloaded an empty installer from {url}. Try again."
            )),
            Some(s) if s.starts_with("failed ") => return Err(anyhow!(
                "The OpenResearch installer failed on '{host}' (exit {}): {detail}. Try again.",
                &s[7..]
            )),
            _ => return Err(anyhow!(
                "The install on '{host}' stopped without reporting a result. Try again."
            )),
        }
    } else {
        let tag = match laptop.canary_tag() {
            Some(tag) => tag.to_owned(),
            None => laptop
                .latest_canary_tag(Duration::from_secs(15))
                .await
                .with_context(|| {
                    format!("Could not find the latest canary build to install on '{host}'")
                })?,
        };
        install_canary_orx(laptop, ssh, &paths.binary, &tag, installed).await?;
    }
    match probe_remote_orx_path(ssh, &paths.binary).await? {
        RemoteOrxProbe::Trusted(orx) => Ok(orx),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(&host, &rejection)),
        RemoteOrxProbe::Missing => Err(anyhow!(
            "The installer finished, but no working `orx` binary was found on '{host}'."
        )),
    }
}

const CANARY_REFERENCE_TARGET: &str = "x86_64-unknown-linux-musl";

fn canary_cli_target(uname: &str) -> Option<&'static str> {
    match uname.split_whitespace().collect::<Vec<_>>()[..] {
        ["Linux", "x86_64"] => Some("x86_64-unknown-linux-musl"),
        ["Linux", "aarch64" | "arm64"] => Some("aarch64-unknown-linux-musl"),
        ["Darwin", "x86_64"] => Some("x86_64-apple-darwin"),
        ["Darwin", "arm64"] => Some("aarch64-apple-darwin"),
        _ => None,
    }
}

async fn install_canary_orx(
    laptop: &dyn Laptop,
    ssh: &mut Session,
    binary: &str,
    tag: &str,
    installed: Option<&str>,
) -> Result<()> {
    let host = ssh.host.clone();
    if installed == Some(tag) {
        return Ok(());
    }

    let output = ssh
        .run(Record::Uname, r#"field uname "$(uname -sm)""#)
        .await
        .map_err(|error| anyhow!("Can't check the platform of '{host}': {error}"))?;
    let uname = output
        .fields
        .get("uname")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            anyhow!("Can't check the platform of '{host}': `uname -sm` printed nothing.")
        })?;
    let triple = canary_cli_target(uname).ok_or_else(|| {
        anyhow!(
            "OpenResearch has no build for '{host}', which runs {uname}. It runs on 64-bit Linux and macOS, on x86_64 or ARM."
        )
    })?;

    let url = laptop.canary_cli_url(tag, triple);
    let (tag, url, sha256) = match laptop.published_sha256(&url).await? {
        Some(sha256) => (tag.to_string(), url, sha256),
        None => {
            let reference = laptop.canary_cli_url(tag, CANARY_REFERENCE_TARGET);
            let published =
                reference != url && laptop.published_sha256(&reference).await?.is_some();
            if published {
                return Err(canary_cli_missing(&host, tag, triple, true));
            }
            let latest = laptop
                .latest_canary_tag(Duration::from_secs(15))
                .await
                .with_context(|| {
                    format!("Could not find the latest canary build to install on '{host}'")
                })?;
            if installed == Some(latest.as_str()) {
                return Ok(());
            }
            let latest_url = laptop.canary_cli_url(&latest, triple);
            match laptop.published_sha256(&latest_url).await? {
                Some(sha256) if latest != tag => (latest, latest_url, sha256),
                _ => return Err(canary_cli_missing(&host, tag, triple, false)),
            }
        }
    };

    let command = ssh.login(&canary_cli_installer(&url, &sha256, binary)?);
    let output = ssh
        .run(Record::Canary, &command)
        .await
        .map_err(|error| anyhow!("Could not install OpenResearch on '{host}': {error}"))?;
    canary_install_result(laptop, &host, &tag, &url, &sha256, binary, &output)
}

fn canary_cli_missing(
    host: &str,
    tag: &str,
    triple: &str,
    build_published: bool,
) -> system::error::Error {
    if build_published {
        anyhow!(
            "This computer runs OpenResearch {tag}, which has no {triple} build for '{host}'. Switch OpenResearch on this computer to stable releases, then reconnect."
        )
    } else {
        anyhow!(
            "This computer runs OpenResearch {tag}, which is no longer available to install on '{host}'. Update OpenResearch on this computer, then reconnect."
        )
    }
}

fn canary_cli_installer(url: &str, sha256: &str, binary: &str) -> Result<String> {
    let dir = posix_path_parent(binary)
        .ok_or_else(|| anyhow!("OpenResearch binary has no install directory"))?;
    let url = system::process::sh_quote(url);
    let sha256 = system::process::sh_quote(sha256);
    let binary = system::process::sh_quote(binary);
    let staged = system::process::sh_quote(&posix_join(&dir, ".orx-install"));
    let dir = system::process::sh_quote(&dir);
    Ok(format!(
        "report() {{ field canary \"$*\"; exit 0; }}; \
         tmp=$(mktemp -d 2>/dev/null) || report tmp; \
         trap 'rm -rf \"$tmp\"' EXIT; \
         curl --proto '=https' --tlsv1.2 -fLsS -o \"$tmp/orx.tar.gz\" {url} 2>\"$tmp/err\" \
         || report download \"$(tail -n 1 \"$tmp/err\")\"; \
         sum=$(sha256sum \"$tmp/orx.tar.gz\" 2>/dev/null || shasum -a 256 \"$tmp/orx.tar.gz\" 2>/dev/null) \
         || report no-sha256; \
         [ \"${{sum%% *}}\" = {sha256} ] || report checksum \"${{sum%% *}}\"; \
         tar -xzf \"$tmp/orx.tar.gz\" -C \"$tmp\" orx 2>\"$tmp/err\" \
         || report unpack \"$(tail -n 1 \"$tmp/err\")\"; \
         staged=; \
         {{ mkdir -p {dir} && staged=$(mktemp {staged}.XXXXXX) && cat \"$tmp/orx\" > \"$staged\" && chmod 755 \"$staged\"; }} 2>\"$tmp/err\" \
         || {{ [ -z \"$staged\" ] || rm -f \"$staged\"; report write \"$(tail -n 1 \"$tmp/err\")\"; }}; \
         protocol=$(\"$staged\" --no-telemetry version --dashboard-protocol 2>/dev/null); \
         [ \"$protocol\" = 'ORX_DASHBOARD_PROTOCOL={DASHBOARD_PROTOCOL}' ] || {{ rm -f \"$staged\"; report protocol; }}; \
         mv -f \"$staged\" {binary} 2>\"$tmp/err\" \
         || {{ rm -f \"$staged\"; report write \"$(tail -n 1 \"$tmp/err\")\"; }}; \
         report ok"
    ))
}

fn canary_install_result(
    laptop: &dyn Laptop,
    host: &str,
    tag: &str,
    url: &str,
    sha256: &str,
    binary: &str,
    output: &Reply,
) -> Result<()> {
    let report = output
        .fields
        .get("canary")
        .map(String::as_str)
        .ok_or_else(|| {
            anyhow!("The install on '{host}' stopped without reporting a result. Try again.")
        })?;
    let (outcome, detail) = report.split_once(' ').unwrap_or((report, ""));
    match outcome {
        "ok" => Ok(()),
        "tmp" => Err(anyhow!(
            "Couldn't create a temporary directory on '{host}' to download OpenResearch. Check that its temporary directory is writable and has free space, then try again."
        )),
        "download" => Err(anyhow!(
            "'{host}' couldn't download {url}: {detail}. Check that '{host}' can reach github.com, then try again."
        )),
        "no-sha256" => Err(anyhow!(
            "'{host}' has neither `sha256sum` nor `shasum`, so OpenResearch can't verify the download. Install coreutils on '{host}', then try again."
        )),
        "checksum" => Err(anyhow!(
            "The download of {url} on '{host}' doesn't match its published checksum (expected {sha256}, got {detail}). Try again."
        )),
        "unpack" => Err(anyhow!(
            "Couldn't unpack {url} on '{host}': {detail}. Try again."
        )),
        "write" => Err(anyhow!(
            "Couldn't install `orx` at {binary} on '{host}': {detail}. Choose a binary path you can write to, then try again."
        )),
        "protocol" => Err(anyhow!(
            "OpenResearch {tag} doesn't work with this computer's {}, so it wasn't installed on '{host}'. Update OpenResearch on this computer, then reconnect.",
            laptop.build_id()
        )),
        _ => Err(anyhow!(
            "The install on '{host}' reported an unknown result: {report}. Try again."
        )),
    }
}
