use base64::Engine as _;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::session::{Record, Reply, Session, LOGIN_PATH_LIMIT};
use super::RemoteInstallPathsInfo;
use system::error::{anyhow, Context, Result};
use system::process::sh_quote;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemoteOrx {
    pub(super) path: String,
    pub(super) version: String,
    pub(super) build_id: Option<String>,
    pub(super) protocol: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemoteInstallPaths {
    pub(super) user: String,
    pub(super) binary: String,
    pub(super) database: String,
    pub(super) cache: String,
    pub(super) settings: String,
}

pub(super) fn install_paths_for_request(
    mut current: RemoteInstallPaths,
    requested: Option<RemoteInstallPathsInfo>,
    update_binary: Option<String>,
) -> Result<RemoteInstallPaths> {
    if let Some(binary) = update_binary {
        current.binary = binary;
    } else if let Some(requested) = requested {
        for (field, value) in [
            ("Binary", &requested.binary),
            ("Database", &requested.database),
            ("Repository storage path", &requested.cache),
        ] {
            if value.bytes().any(|b| b.is_ascii_control()) {
                return Err(anyhow!(
                    "{field} contains a line break or control character."
                ));
            }
        }
        current.binary = requested.binary;
        current.database = requested.database;
        current.cache = requested.cache;
    }
    Ok(current)
}

pub(super) enum RemoteOrxProbe {
    Missing,
    Trusted(RemoteOrx),
    Rejected(RemoteOrxRejection),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemoteOrxRejection {
    path: String,
    not_owned: bool,
    writable: Vec<String>,
}

impl RemoteOrxRejection {
    fn repair_command(&self) -> Option<String> {
        (!self.writable.is_empty()).then(|| {
            format!(
                "chmod go-w {}",
                self.writable
                    .iter()
                    .map(|path| system::process::sh_quote(path))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        })
    }
}

#[derive(Debug)]
struct RemoteOrxRejected {
    host: String,
    rejection: RemoteOrxRejection,
}

impl std::fmt::Display for RemoteOrxRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&remote_orx_rejection_message(&self.host, &self.rejection))
    }
}

impl std::error::Error for RemoteOrxRejected {}

pub(super) fn repair_command_for(error: &system::error::Error) -> Option<String> {
    error
        .downcast_ref::<RemoteOrxRejected>()
        .and_then(|rejected| rejected.rejection.repair_command())
}

pub(super) fn remote_orx_rejection_error(
    host: &str,
    rejection: &RemoteOrxRejection,
) -> system::error::Error {
    system::error::Error::new(RemoteOrxRejected {
        host: host.to_string(),
        rejection: rejection.clone(),
    })
}

fn remote_orx_rejection_message(host: &str, rejection: &RemoteOrxRejection) -> String {
    let mut problems = Vec::new();
    if rejection.not_owned {
        problems.push(format!(
            "{} is owned by neither the remote user nor root",
            rejection.path
        ));
    }
    problems.extend(
        rejection
            .writable
            .iter()
            .map(|entry| format!("{entry} is group- or world-writable")),
    );
    let problems = if problems.is_empty() {
        format!("{} failed the executable trust checks", rejection.path)
    } else {
        problems.join("; ")
    };
    let inspect = std::iter::once(&rejection.path)
        .chain(
            rejection
                .writable
                .iter()
                .filter(|entry| *entry != &rejection.path),
        )
        .map(|path| system::process::sh_quote(path))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "An `orx` binary exists on '{host}' at {path}, but OpenResearch will not run it: {problems}. \
         Inspect it over SSH with `ls -ld {inspect}` and repair the permissions or ownership yourself \
         (for example `chmod go-w` on writable paths); OpenResearch does not modify an intentionally shared directory.",
        path = rejection.path,
    )
}

fn is_posix_absolute(path: &str) -> bool {
    path.starts_with('/') && !path.split('/').any(|part| part == "..")
}

pub(super) fn posix_join(dir: &str, file: &str) -> String {
    format!("{}/{}", dir.trim_end_matches('/'), file)
}

pub(super) fn posix_path_parent(path: &str) -> Option<String> {
    if !is_posix_absolute(path) || path == "/" {
        return None;
    }
    path.rsplit_once('/')
        .map(|(parent, _)| posix_parent(parent))
}

fn storage_root(path: &str, filename: &str, label: &str) -> Result<String> {
    if !is_posix_absolute(path) {
        return Err(anyhow!("{label} must be an absolute path without . or .."));
    }
    let (parent, last) = path
        .rsplit_once('/')
        .expect("a leading slash guarantees one");
    if last != filename {
        return Err(anyhow!("{label} must end in /{filename}"));
    }
    Ok(posix_parent(parent))
}

fn posix_parent(parent: &str) -> String {
    if parent.is_empty() {
        "/".to_string()
    } else {
        parent.to_string()
    }
}

fn is_macos_app_path(path: &str) -> bool {
    path.ends_with(".app/Contents/MacOS/orx") || path.ends_with(".app/Contents/MacOS/OpenResearch")
}

fn is_appimage_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".appimage")
}

pub(super) fn is_desktop_app_path(path: &str) -> bool {
    is_macos_app_path(path) || is_appimage_path(path)
}

pub(super) fn remote_orx_exec(path: &str) -> String {
    if is_appimage_path(path) {
        format!("{} server", system::process::sh_quote(path))
    } else {
        system::process::sh_quote(path)
    }
}

pub(super) fn validated_storage_roots(paths: &RemoteInstallPaths) -> Result<(String, String)> {
    let data = storage_root(&paths.database, store::STORE_FILE, "Database")?;
    let cache = storage_root(&paths.cache, "repos", "Repository storage path")?;
    Ok((data, cache))
}

pub(super) fn validated_cargo_root(binary: &str) -> Result<String> {
    let bin = storage_root(binary, "orx", "OpenResearch binary")?;
    let (cargo, last) = bin
        .rsplit_once('/')
        .ok_or_else(|| anyhow!("OpenResearch binary has no install directory"))?;
    if last != "bin" {
        return Err(anyhow!("OpenResearch binary must end in /bin/orx"));
    }
    Ok(posix_parent(cargo))
}

pub(super) fn dev_remote_registry() -> Option<std::ffi::OsString> {
    std::env::var_os("ORX_DEV_REMOTES")
        .filter(|_| option_env!("ORX_OFFICIAL_RELEASE_BUILD").is_none())
}

fn dev_remote_paths(host: &str) -> Result<Option<RemoteInstallPaths>> {
    let Some(registry) = dev_remote_registry() else {
        return Ok(None);
    };
    #[derive(Deserialize)]
    struct DevRemote {
        root: String,
        user: String,
    }
    let entry = std::path::PathBuf::from(registry).join(format!("{:x}", Sha256::digest(host)));
    let raw = match std::fs::read(&entry) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(anyhow!(
                "Install this worktree's OpenResearch on '{host}' with node scripts/dev.ts remote {host}."
            ));
        }
        result => result.with_context(|| {
            format!(
                "Could not read dev install for '{host}' at {}",
                entry.display()
            )
        })?,
    };
    let DevRemote { root, user } =
        serde_json::from_slice::<DevRemote>(&raw).with_context(|| {
            format!(
                "Could not parse dev install for '{host}' at {}",
                entry.display()
            )
        })?;
    if !is_posix_absolute(&root) || root == "/" {
        return Err(anyhow!(
            "Invalid dev root for '{host}': {root}. Run node scripts/dev.ts remote {host} again."
        ));
    }
    Ok(Some(RemoteInstallPaths {
        user,
        binary: posix_join(&root, "bin/orx"),
        database: posix_join(&root, "data/store.db"),
        cache: posix_join(&root, "cache/repos"),
        settings: posix_join(&root, "config/settings.json"),
    }))
}

pub(super) async fn discover(
    ssh: &mut Session,
    find: bool,
) -> Result<(RemoteInstallPaths, Option<RemoteOrx>)> {
    let host = ssh.host.clone();
    if let Some(paths) = dev_remote_paths(&host)? {
        let found = match probe_remote_orx_path(ssh, &paths.binary).await? {
            RemoteOrxProbe::Trusted(orx) => orx,
            RemoteOrxProbe::Rejected(rejection) => return Err(remote_orx_rejection_error(&host, &rejection)),
            RemoteOrxProbe::Missing => return Err(anyhow!(
                "Could not find the dev build at {} on '{host}'. Run node scripts/dev.ts remote {host} again.",
                paths.binary
            )),
        };
        return Ok((paths, Some(found)));
    }
    let script = concat!(
        r#"root() { case "$2" in /*) field "$1" "$2$3";; *) field "$1" "$HOME/$2$3";; esac; }; "#,
        r#"field user "$(id -un)"; root cargo "${CARGO_HOME:-$HOME/.cargo}" /bin/orx; "#,
        r#"apps="${ORX_APPS_DIR:-/Applications}"; xdg="${XDG_DATA_HOME:-$HOME/.local/share}"; "#,
        r#"[ ${#PATH} -gt $limit ] || field path "$PATH"; p=''; "#,
        r#"root data "${ORX_DATA_DIR:-$xdg/openresearch}" /store.db; "#,
        r#"root cache "${ORX_CACHE_DIR:-$HOME/.cache/openresearch}" /repos; "#,
        r#"root config "${XDG_CONFIG_HOME:-$HOME/.config}" /openresearch/settings.json; "#,
        r#"if [ -x "$apps/OpenResearch.app/Contents/MacOS/orx" ]; then p="$apps/OpenResearch.app/Contents/MacOS/orx"; "#,
        r#"elif [ -x "$HOME/Applications/OpenResearch.app/Contents/MacOS/orx" ]; then p="$HOME/Applications/OpenResearch.app/Contents/MacOS/orx"; "#,
        r#"elif [ -f "$xdg/applications/openresearch.desktop" ]; then "#,
        r#"te=$(awk -F= '$1=="TryExec"{sub(/^TryExec=/,""); print; exit}' "$xdg/applications/openresearch.desktop" 2>/dev/null || true); "#,
        r#"if [ -n "$te" ] && [ -x "$te" ]; then p="$te"; fi; fi; "#,
        r#"if [ -z "$p" ]; then p=$(command -v orx 2>/dev/null || true); fi; "#,
        r#"case "$p" in ''|/*) ;; *) p="$PWD/$p";; esac; field candidate "$p""#,
    );
    let login = ssh.login(&format!("limit={LOGIN_PATH_LIMIT}; {script}"));
    let mut fields = ssh
        .run(Record::Login, &login)
        .await
        .map_err(|error| anyhow!("Can't resolve OpenResearch paths on '{host}': {error}"))?
        .fields;
    let mut required = |key: &str| {
        fields
            .remove(key)
            .filter(|value| !value.is_empty() && (key == "user" || value.starts_with('/')))
            .ok_or_else(|| anyhow!("Could not resolve OpenResearch paths on '{host}'."))
    };
    let mut paths = RemoteInstallPaths {
        user: required("user")?,
        binary: required("cargo")?,
        database: required("data")?,
        cache: required("cache")?,
        settings: required("config")?,
    };
    ssh.login_path = fields
        .remove("path")
        .filter(|path| !path.contains(|c: char| c.is_ascii_control() || c == '\u{fffd}'));
    let candidate = fields.remove("candidate").filter(|s| find && !s.is_empty());
    let probe = candidate.as_deref().map(|p| remote_orx_probe(ssh, p));
    let (settings, reply) = ssh.settings(&paths.settings, probe.as_deref()).await?;
    for (field, value) in settings.paths {
        let Some(value) = value.as_str() else {
            continue;
        };
        if value.bytes().any(|b| b.is_ascii_control()) {
            return Err(anyhow!(
                "{field} in {} on '{host}' contains a line break or control character. Fix it in that file, then reconnect.",
                paths.settings
            ));
        }
        if is_posix_absolute(value) {
            match field.as_str() {
                "orxBinaryPath" => paths.binary = value.to_owned(),
                "dataDir" => paths.database = posix_join(value, store::STORE_FILE),
                "cacheDir" => paths.cache = posix_join(value, "repos"),
                _ => unreachable!(),
            }
        }
    }
    if !find {
        return Ok((paths, None));
    }
    let mut probe = reply
        .map(classify_probe_output)
        .unwrap_or(RemoteOrxProbe::Missing);
    if !matches!(probe, RemoteOrxProbe::Trusted(_)) && candidate.as_ref() != Some(&paths.binary) {
        let fallback = probe_remote_orx_path(ssh, &paths.binary).await?;
        if !matches!(fallback, RemoteOrxProbe::Missing) {
            probe = fallback;
        }
    }
    match probe {
        RemoteOrxProbe::Trusted(orx) => Ok((paths, Some(orx))),
        RemoteOrxProbe::Missing => Ok((paths, None)),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(&host, &rejection)),
    }
}

fn remote_orx_probe(ssh: &Session, path: &str) -> String {
    let env = ssh
        .login_path
        .as_deref()
        .map(|p| format!("export PATH={}; ", sh_quote(p)))
        .unwrap_or_default();
    let resolve = if dev_remote_registry().is_some() {
        r#"[ "$resolved" = "$p" ] || p=;"#
    } else {
        "p=$resolved;"
    };
    let path = sh_quote(path);
    let probe = format!(
        "{env}p={path}; resolved=$(readlink -f \"$p\" 2>/dev/null || realpath \"$p\" 2>/dev/null || true); {resolve} \
         if [ -n \"$p\" ] && [ -x \"$p\" ]; then \
         owner=$(find \"$p\" -prune \\( -user \"$(id -u)\" -o -user 0 \\) -print 2>/dev/null); \
         dir=$(dirname \"$p\") || exit 1; \
         writable() {{ if [ \"$(id -gn 2>/dev/null)\" = \"$(id -un)\" ]; then \
         find \"$1\" -prune \\( -perm -002 -o \\( -perm -020 ! -group \"$(id -g)\" \\) \\) -print; \
         else find \"$1\" -prune \\( -perm -020 -o -perm -002 \\) -print; fi; }}; \
         bin=$(writable \"$p\") && parent=$(writable \"$dir\") || exit 1; \
         if [ -z \"$owner\" ] || [ -n \"$bin$parent\" ]; then \
         field rejected \"$p\"; if [ -z \"$owner\" ]; then field not_owned 1; fi; field writable_bin \"$bin\"; field writable_dir \"$parent\"; \
         else \
         case \"$p\" in *.[Aa][Pp][Pp][Ii][Mm][Aa][Gg][Ee]) set -- \"$p\" server;; *) set -- \"$p\";; esac; \
         v=; b=; d=; set -f; IFS=$NL; \
         if identity=$(\"$@\" --no-telemetry version --identity 2>/dev/null); then \
         for line in $identity; do case $line in ORX_VERSION=*) v=${{line#*=}};; ORX_BUILD_ID=*) b=${{line#*=}};; ORX_DASHBOARD_PROTOCOL=*) d=$line;; esac; done; fi; \
         if [ -z \"$v\" ] || [ -z \"$b\" ] || [ -z \"${{d#*=}}\" ]; then \
         v=$(\"$@\" --version 2>/dev/null || true); \
         b=$(\"$@\" --no-telemetry version --build-id 2>/dev/null || true); \
         d=$(\"$@\" --no-telemetry version --dashboard-protocol 2>/dev/null || true); fi; \
         field path \"$p\"; field version \"$v\"; field build \"$b\"; field protocol \"$d\"; fi; fi"
    );
    if ssh.login_path.is_some() {
        probe
    } else {
        ssh.login(&probe)
    }
}

fn classify_probe_output(reply: Reply) -> RemoteOrxProbe {
    let mut fields = reply.fields;
    if let Some(path) = fields.remove("rejected") {
        let parent = posix_path_parent(&path);
        let writable = [
            fields.remove("writable_bin").filter(|p| p == &path),
            fields
                .remove("writable_dir")
                .filter(|p| Some(p) == parent.as_ref()),
        ]
        .into_iter()
        .flatten()
        .collect();
        return RemoteOrxProbe::Rejected(RemoteOrxRejection {
            path,
            writable,
            not_owned: fields.contains_key("not_owned"),
        });
    }
    let Some(path) = fields.remove("path").filter(|p| p.starts_with('/')) else {
        return RemoteOrxProbe::Missing;
    };
    let Some(version) = fields
        .get("version")
        .map(|v| v.strip_prefix("orx ").unwrap_or(v))
        .filter(|v| !v.is_empty())
    else {
        return RemoteOrxProbe::Missing;
    };
    RemoteOrxProbe::Trusted(RemoteOrx {
        path,
        version: version.to_owned(),
        build_id: fields.remove("build").filter(|s| !s.is_empty()),
        protocol: fields
            .get("protocol")
            .and_then(|s| s.strip_prefix("ORX_DASHBOARD_PROTOCOL="))
            .and_then(|s| s.parse().ok()),
    })
}

pub(super) async fn probe_remote_orx_path(ssh: &mut Session, path: &str) -> Result<RemoteOrxProbe> {
    let probe = remote_orx_probe(ssh, path);
    let output = ssh
        .run(Record::Probe, &probe)
        .await
        .map_err(|error| anyhow!("Can't check OpenResearch on '{}': {error}", ssh.host))?;
    Ok(classify_probe_output(output))
}

pub(super) async fn save_remote_install_paths(
    ssh: &mut Session,
    paths: &RemoteInstallPaths,
) -> Result<()> {
    let host = ssh.host.clone();
    let (data, cache) = validated_storage_roots(paths)?;
    let mut updates = serde_json::Map::from_iter([
        ("dataDir".to_owned(), data.into()),
        ("cacheDir".to_owned(), cache.into()),
    ]);
    if !is_desktop_app_path(&paths.binary) {
        updates.insert("orxBinaryPath".to_owned(), paths.binary.clone().into());
    }
    let settings_path = &paths.settings;
    let parent_dir = posix_path_parent(settings_path)
        .ok_or_else(|| anyhow!("Remote settings path has no parent directory"))?;
    let lock_path = posix_join(&parent_dir, "settings.lock");
    let updates_json = serde_json::to_string(&updates)?;
    let script = r#"
import fcntl, json, os, sys
settings_path, lock_path, updates_raw = sys.argv[1:4]
os.makedirs(os.path.dirname(settings_path), exist_ok=True)
os.umask(0o077)
with open(lock_path, "a+") as lock_file:
    fcntl.flock(lock_file.fileno(), fcntl.LOCK_EX)
    if os.path.isfile(settings_path):
        with open(settings_path, "r", encoding="utf-8") as fh:
            data = json.load(fh)
    else:
        data = {}
    if not isinstance(data, dict):
        raise SystemExit("settings is not a JSON object")
    data.update(json.loads(updates_raw))
    tmp = f"{settings_path}.tmp.{os.getpid()}"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as out:
            json.dump(data, out, indent=2)
            out.write("\n")
        os.replace(tmp, settings_path)
    except Exception:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise
"#;
    let command = format!(
        "if command -v python3 >/dev/null 2>&1; then \
           python3 -c 'import base64,sys;exec(base64.b64decode(sys.argv.pop(1)))' {} {} {} {}; \
         else field python missing; fi",
        base64::engine::general_purpose::STANDARD.encode(script),
        sh_quote(settings_path),
        sh_quote(&lock_path),
        sh_quote(&updates_json),
    );
    let output = ssh
        .run(Record::SettingsWrite, &command)
        .await
        .map_err(|error| anyhow!("Could not save OpenResearch settings on '{host}': {error}"))?;
    if output.fields.contains_key("python") {
        let (existing, _) = ssh.settings(settings_path, None).await?;
        let already_matches = updates
            .iter()
            .all(|(key, value)| existing.paths.get(key) == Some(value));
        if already_matches {
            return Ok(());
        }
        if existing.empty {
            let body = serde_json::to_string_pretty(&updates)?
                .lines()
                .map(sh_quote)
                .collect::<Vec<_>>()
                .join(" ");
            let quoted_path = system::process::sh_quote(settings_path);
            let quoted_parent = system::process::sh_quote(&parent_dir);
            let quoted_lock = system::process::sh_quote(&lock_path);
            let create_cmd = format!(
                "mkdir -p {quoted_parent} && umask 077 && \
                 create_fresh() {{ \
                   tmp={quoted_path}.tmp.$$ && trap 'rm -f \"$tmp\"' EXIT && \
                   printf '%s\\n' {body} > \"$tmp\" && chmod 600 \"$tmp\" && \
                   if ln \"$tmp\" {quoted_path} 2>/dev/null; then \
                     rm -f \"$tmp\" && trap - EXIT; \
                   else \
                     field exists 1; \
                   fi; \
                 }}; \
                 if command -v flock >/dev/null 2>&1; then \
                   ( flock -x 9 && create_fresh ) 9>{quoted_lock}; \
                 else \
                   create_fresh; \
                 fi"
            );
            let created = ssh
                .run(Record::SettingsCreate, &create_cmd)
                .await
                .map_err(|error| {
                    anyhow!("Could not save OpenResearch settings on '{host}': {error}")
                })?;
            if !created.fields.contains_key("exists") {
                return Ok(());
            }
        }
        return Err(anyhow!(
            "Could not safely update existing OpenResearch settings on '{host}' because python3 \
             is not available to lock settings.json."
        ));
    }
    Ok(())
}
