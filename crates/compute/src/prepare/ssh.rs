use crate::backend::{LaunchSpec, RunSpec};
use system::error::Result;

pub fn launch_spec(spec: &RunSpec, command: &str) -> Result<LaunchSpec> {
    let settings = system::settings::read()?.ssh()?;
    let (host, options) = crate::jobs::ssh::resolve_options(spec, &settings)?;
    let launch = crate::adapters::ssh::LaunchOptions {
        run_sh: Some(format!(
            "{} {} {}",
            crate::TENSORBOARD_LOGDIR_EXPORT,
            crate::OUTPUT_DIR_EXPORT,
            crate::staged_script(command)
        )),
        container_reference: options.container,
        root: Some(crate::adapters::ssh::engine_root(
            options.remote_root.as_deref(),
        )),
        ..Default::default()
    };
    Ok(LaunchSpec {
        kind: "ssh_job".into(),
        target: Some(host),
        options: serde_json::to_value(launch)?,
    })
}
