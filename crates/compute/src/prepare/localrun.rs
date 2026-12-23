use std::path::Path;

use crate::backend::{LaunchSpec, RunSpec};
use crate::Source;
use system::error::{anyhow, Result};

pub fn launch_spec(
    spec: &RunSpec,
    source: &Source,
    command: &str,
    kind: &str,
) -> Result<LaunchSpec> {
    let backend = kind.trim_end_matches("_job");
    if spec.flavor.is_some() {
        return Err(anyhow!("--backend {backend} does not take --flavor."));
    }
    if spec.image.is_some() {
        return Err(anyhow!(
            "--image doesn't apply to --backend {backend} — the controller uses this machine's own environment."
        ));
    }
    let launch = crate::adapters::ssh::LaunchOptions {
        run_sh: Some(crate::checkout_script(
            Path::new(&spec.project.repo_path),
            &source.revision,
            &system::process::local_run_command(command),
        )),
        ..Default::default()
    };
    Ok(LaunchSpec {
        kind: kind.into(),
        target: None,
        options: serde_json::to_value(launch)?,
    })
}
