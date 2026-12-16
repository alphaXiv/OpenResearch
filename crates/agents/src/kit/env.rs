use std::path::PathBuf;

pub fn child_path() -> Option<std::ffi::OsString> {
    let mut path = orx_bin_dir()?.into_os_string();
    if let Some(existing) = system::shell_env::search_path().filter(|p| !p.is_empty()) {
        path.push(system::shell_env::PATH_LIST_SEPARATOR);
        path.push(existing);
    }
    Some(path)
}

pub fn prepare_env(cmd: &mut tokio::process::Command) {
    if let Some(path) = child_path() {
        cmd.env("PATH", path);
    }
    system::shell_env::restore_host_gui_env(cmd.as_std_mut());
    for (key, value) in system::synced_env::list_synced_env() {
        if system::shell_env::var(&key).is_none() {
            cmd.env(key, value);
        }
    }
    remote::ssh::prepare_sharing_env(cmd);
    cmd.env("DISABLE_AUTOUPDATER", "1");
    cmd.env_remove("ORX_INVOCATION_CONTEXT");
}

pub fn orx_bin_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // A rebuild under a live `orx up` leaves current_exe unresolvable on Linux;
    // the un-canonicalized path still names the right directory.
    let exe = system::paths::canonicalize(&exe).unwrap_or(exe);
    exe.parent()
        .filter(|dir| {
            dir.is_absolute()
                && !dir
                    .to_string_lossy()
                    .contains(system::shell_env::PATH_LIST_SEPARATOR)
        })
        .map(std::path::Path::to_path_buf)
}

pub fn xdg_config_home() -> PathBuf {
    // Ignore an unset *or* empty value — a set-but-empty XDG_CONFIG_HOME would
    // otherwise resolve to a relative `opencode/` path under the cwd.
    system::config::test_contained(
        system::shell_env::var("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                system::config::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".config")
            }),
    )
}
