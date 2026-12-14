use crate::error::Result;

pub use orx_account::config::*;
pub use orx_compute::config::{
    set_ssh_default, set_ssh_host, ssh_config, ssh_settings, SshHostSettings,
};
pub use orx_runs::env::saved_project_env;

#[cfg(desktop_app)]
pub fn desktop_zoom_percent() -> i32 {
    crate::telemetry::load_settings()
        .and_then(|settings| settings.desktop_zoom_percent)
        .filter(|percent| (50..=200).contains(percent))
        .unwrap_or(100)
}

#[cfg(desktop_app)]
pub fn set_desktop_zoom_percent(percent: i32) -> Result<()> {
    crate::telemetry::mutate_settings(|settings| settings.desktop_zoom_percent = Some(percent))?;
    Ok(())
}

pub fn set_settings_data_dir(data_dir: Option<String>) -> Result<()> {
    crate::telemetry::set_persisted_data_dir(data_dir)?;
    Ok(())
}

pub fn compute_default() -> Option<(String, Option<String>)> {
    crate::telemetry::compute_default()
}

pub fn set_compute_default(backend: Option<String>, flavor: Option<String>) -> Result<()> {
    crate::telemetry::set_compute_default(backend, flavor)?;
    Ok(())
}

pub fn disabled_lit_sources() -> Vec<String> {
    crate::telemetry::disabled_lit_sources()
}

pub fn github_for_new_projects() -> bool {
    crate::telemetry::github_for_new_projects()
}

pub fn set_github_for_new_projects(enabled: bool) -> Result<()> {
    crate::telemetry::set_github_for_new_projects(enabled)?;
    Ok(())
}

pub fn set_auto_update_enabled(enabled: bool) -> Result<()> {
    crate::telemetry::set_auto_update_enabled(enabled)?;
    Ok(())
}

pub fn github_default_prompt_seen() -> bool {
    crate::telemetry::github_default_prompt_seen()
}

pub fn set_github_default_prompt_seen(seen: bool) -> Result<()> {
    crate::telemetry::set_github_default_prompt_seen(seen)?;
    Ok(())
}
