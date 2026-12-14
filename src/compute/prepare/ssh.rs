use crate::compute::api::RunSpec;
use store::LaunchSpec;
use system::error::Result;

pub fn launch_spec(spec: &RunSpec, command: &str) -> Result<LaunchSpec> {
    let settings = system::settings::ssh_settings()?;
    let (host, options) = crate::jobs::ssh::resolve_options(spec, &settings)?;
    let launch = crate::compute::adapters::ssh::LaunchOptions {
        run_sh: Some(format!(
            "{} {}",
            crate::compute::TENSORBOARD_LOGDIR_EXPORT,
            crate::compute::staged_script(command)
        )),
        container_reference: options.container,
        root: Some(crate::compute::adapters::ssh::engine_root(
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
