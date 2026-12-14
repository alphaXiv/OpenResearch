use std::collections::HashMap;
use std::path::PathBuf;

use crate::error::{anyhow, Result};
pub use orx_account::config::*;
pub use orx_system::settings::{SshHostSettings, SshSettings};

pub const RUN_ID_ENV: &str = "ORX_RUN_ID";

pub fn merge_saved_env(
    project_vars: impl IntoIterator<Item = (String, String)>,
) -> HashMap<String, String> {
    let mut env: HashMap<_, _> = list_synced_env().into_iter().collect();
    env.extend(project_vars);
    env
}

pub fn ssh_config() -> PathBuf {
    if let Some(config) = env_path("ORX_SSH_CONFIG") {
        return config;
    }
    static GENERATED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    GENERATED
        .get_or_init(|| {
            crate::jobs::ssh::hosts::config_file(!cfg!(test)).unwrap_or_else(|error| {
                eprintln!("orx: {error:#}");
                config_dir().join("ssh").join("config")
            })
        })
        .clone()
}

pub fn ssh_settings() -> Result<SshSettings> {
    let raw = match std::fs::read_to_string(orx_system::settings::settings_path()) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.into()),
    };
    let settings: orx_system::settings::Settings =
        serde_json::from_str(&raw).map_err(|error| anyhow!("Cannot read SSH settings: {error}"))?;
    for options in settings.ssh.hosts.values() {
        crate::jobs::ssh::validate_host_options(options)?;
    }
    Ok(settings.ssh)
}

pub fn set_ssh_host(host: String, options: SshHostSettings) -> Result<()> {
    crate::jobs::ssh::validate_host_options(&options)?;
    orx_system::settings::set_ssh_host(host, options)?;
    Ok(())
}

pub fn set_ssh_default(host: Option<String>) -> Result<()> {
    orx_system::settings::set_ssh_default(host)?;
    Ok(())
}
