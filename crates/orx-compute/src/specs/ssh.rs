use crate::api::LaunchSpec;
use crate::error::Result;

pub fn launch_spec(args: &crate::api::RunSpec, command: &str) -> Result<LaunchSpec> {
    let settings = crate::config::ssh_settings()?;
    let (host, options) = crate::jobs::ssh::resolve_options(args, &settings)?;
    let launch = crate::adapters::ssh::LaunchOptions {
        run_sh: Some(format!(
            "{} {}",
            crate::source::TENSORBOARD_LOGDIR_EXPORT,
            crate::source::staged_script(command)
        )),
        container_reference: options.container,
        root: Some(crate::api::engine_root(options.remote_root.as_deref())),
        ..Default::default()
    };
    Ok(LaunchSpec {
        kind: "ssh_job".into(),
        target: Some(host),
        options: serde_json::to_value(launch)?,
    })
}
