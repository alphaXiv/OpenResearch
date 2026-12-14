pub(crate) mod cleanup;

use std::time::Duration;

use crate::compute::api::RunSpec;
use remote::ssh::sh_quote;
use system::error::{anyhow, Context, Result};

pub fn remote_run_dir(root: Option<&str>, run_id: &str) -> String {
    match root {
        Some(root) => format!("{root}/runs/{run_id}"),
        None => format!(".orx/runs/{run_id}"),
    }
}

fn remote_source_dir(root: Option<&str>) -> String {
    match root {
        Some(root) => format!("{root}/source"),
        None => ".orx/source".into(),
    }
}

pub(crate) fn shell_path(path: &str) -> String {
    if path.starts_with('/') {
        sh_quote(path)
    } else {
        format!("\"$HOME/{path}\"")
    }
}

pub fn resolve_options(
    spec: &RunSpec,
    settings: &system::settings::SshSettings,
) -> Result<(String, system::settings::SshHostSettings)> {
    let host = spec
        .host
        .as_ref()
        .or(settings.default_host.as_ref())
        .filter(|host| !host.trim().is_empty())
        .ok_or_else(|| {
            anyhow!("SSH requires --host <alias> or a default host saved in SSH compute settings.")
        })?
        .clone();
    let saved = settings.hosts.get(&host).cloned().unwrap_or_default();
    let container = if spec.no_container {
        None
    } else {
        spec.container.clone().or_else(|| saved.container.clone())
    };
    let options = system::settings::SshHostSettings { container, ..saved };
    system::settings::validate_host_options(&options)?;
    Ok((host, options))
}

const HOST_PROCESS_HELPERS: &str = r#"
host_process_alive() {
    local p="$1" stat fields pgid state file
    if [ -r "/proc/$p/stat" ]; then
        IFS= read -r stat < "/proc/$p/stat" || return 1
        stat=${stat##*) }
        read -ra fields <<< "$stat"
        if [ "${fields[0]}" != Z ] && [ "${fields[0]}" != X ]; then return 0; fi
        if [ "${fields[2]}" = "$p" ]; then
            for file in /proc/[0-9]*/stat; do
                IFS= read -r stat < "$file" 2>/dev/null || continue
                stat=${stat##*) }
                read -ra fields <<< "$stat"
                if [ "${fields[2]}" = "$p" ] && [ "${fields[0]}" != Z ] && [ "${fields[0]}" != X ]; then return 0; fi
            done
            return 1
        fi
        return 1
    else
        stat=$(ps -o pgid= -o stat= -p "$p" 2>/dev/null) || return 1
        read -r pgid state <<< "$stat"
        if [[ $state != Z* && $state != X* ]]; then return 0; fi
        if [ "$pgid" = "$p" ]; then
            ps -e -o pgid= -o stat= | awk -v p="$p" '$1 == p && $2 !~ /^[ZX]/ { alive=1 } END { exit !alive }'
        else
            return 1
        fi
    fi
}

host_group_alive() {
    local p="$1" file stat fields
    if [ -d /proc ]; then
        for file in /proc/[0-9]*/stat; do
            IFS= read -r stat < "$file" 2>/dev/null || continue
            stat=${stat##*) }
            read -ra fields <<< "$stat"
            if [ "${fields[2]}" = "$p" ] && [ "${fields[0]}" != Z ] && [ "${fields[0]}" != X ]; then return 0; fi
        done
        return 1
    fi
    ps -e -o pgid= -o stat= 2>/dev/null | awk -v p="$p" '$1 == p && $2 !~ /^[ZX]/ { alive=1 } END { exit !alive }'
}
"#;

pub(crate) async fn ask_active_runs() -> Result<remote::ssh::service::ActiveRuns> {
    let data_dir = crate::commands::remote_host::canonical_data_dir()?;
    let server = crate::commands::remote_host::ServerDescriptor::live(&data_dir)
        .await?
        .ok_or_else(|| {
            anyhow!(
                "OpenResearch is not running, so the SSH service can't tell which runs are active."
            )
        })?;
    let url = format!(
        "http://127.0.0.1:{}/api/ssh-service/active-runs",
        server.port
    );
    let response = system::net::loopback_client()
        .timeout(Duration::from_secs(30))
        .build()?
        .get(&url)
        .bearer_auth(&server.token)
        .send()
        .await
        .with_context(|| format!("Could not ask OpenResearch at {url} for active runs"))?;
    if !response.status().is_success() {
        return Err(crate::plane::local_plane::refused(response).await);
    }
    response
        .json()
        .await
        .with_context(|| format!("OpenResearch at {url} answered active runs unreadably"))
}
