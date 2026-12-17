use std::path::PathBuf;

pub fn prepare_env(cmd: &mut tokio::process::Command) {
    if let Some(path) = system::shell_env::child_path() {
        cmd.env("PATH", path);
    }
    system::shell_env::restore_host_gui_env(cmd.as_std_mut());
    system::shell_env::prepare_sharing_env(cmd);
    cmd.env("DISABLE_AUTOUPDATER", "1");
    cmd.env_remove("ORX_INVOCATION_CONTEXT");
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
