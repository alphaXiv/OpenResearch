use std::collections::HashMap;

use crate::backend::{LaunchSpec, RunSpec};
use crate::jobs::{huggingface as hf, vercel};
use crate::Source;
use system::error::Result;

pub async fn launch_spec(
    spec: &RunSpec,
    source: &Source,
    run_id: &str,
    command: &str,
) -> Result<LaunchSpec> {
    let vcpus = vercel::resolve_flavor(spec.flavor.as_deref())?;
    let limits = vercel::launch_limits().await;
    let timeout_seconds = match &spec.timeout {
        Some(t) => hf::parse_timeout(t)?,
        None => limits.default_timeout(),
    };
    vercel::check_timeout(timeout_seconds, &limits)?;
    vercel::check_vcpus(vcpus, &limits)?;

    let image = spec
        .image
        .clone()
        .unwrap_or_else(|| vercel::DEFAULT_IMAGE.to_string());
    let spec = vercel::VercelJobSpec {
        name: vercel::sandbox_name(run_id),
        script: format!(
            "{} {}",
            crate::OUTPUT_DIR_EXPORT,
            crate::gated_script("/tmp/orx-source.tar", command)
        ),
        image,
        vcpus,
        env: HashMap::new(),
        timeout_seconds,
        session_cap: limits.session_cap(),
        region: std::env::var("ORX_VERCEL_REGION")
            .ok()
            .filter(|region| !region.trim().is_empty()),
        tags: super::run_labels(spec, run_id),
        source_archive: Some(source.archive()?.path.clone()),
    };
    Ok(LaunchSpec {
        kind: "vercel_job".into(),
        target: None,
        options: serde_json::to_value(spec)?,
    })
}
