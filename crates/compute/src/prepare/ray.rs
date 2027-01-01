use std::collections::HashMap;

use crate::backend::{LaunchSpec, RunSpec};
use crate::jobs::ray;
use crate::CommitSource;
use system::error::{anyhow, Result};
use system::process::sh_quote;

pub async fn launch_spec(
    spec: &RunSpec,
    source: &CommitSource,
    run_id: &str,
    command: &str,
) -> Result<LaunchSpec> {
    if spec.image.is_some() {
        return Err(anyhow!(
            "--image doesn't apply to --backend ray — the job runs in the cluster's \
             runtime environment, not a per-job container."
        ));
    }
    if spec.host.is_some() {
        return Err(anyhow!(
            "--host only applies with --backend ssh/slurm. Save the Ray Jobs URL in \
             OpenResearch or set ASTROAI_RAY_JOBS_ADDRESS / RAY_DASHBOARD_URL."
        ));
    }
    if spec.manifest.is_some() {
        return Err(anyhow!("--manifest only applies with --backend k8s."));
    }
    if spec.timeout.is_some() {
        return Err(anyhow!(
            "--timeout isn't supported on --backend ray — Ray Jobs have no time limit; \
             the job runs until the command exits. Bound the run in the command itself."
        ));
    }
    let resources = ray::parse_flavor(spec.flavor.as_deref())?;
    let address = ray::resolve_address(None);
    let working_dir = ray::stage_working_dir(&address, source).await?;
    let submission = ray::JobSubmission {
        entrypoint: format!(
            "bash -c {}",
            sh_quote(&format!(
                "{} eval \"$ORX_ENSURE_UV\"\n{command}",
                crate::OUTPUT_DIR_EXPORT
            ))
        ),
        submission_id: run_id.to_string(),
        resources,
        env: HashMap::from([("ORX_ENSURE_UV".to_string(), crate::with_uv(""))]),
        metadata: super::run_labels(spec, run_id),
        working_dir: Some(working_dir),
    };
    Ok(LaunchSpec {
        kind: "ray_job".into(),
        target: Some(address),
        options: serde_json::to_value(submission)?,
    })
}
