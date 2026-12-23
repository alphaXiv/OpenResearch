use std::collections::HashMap;

use crate::backend::{LaunchSpec, RunSpec};
use crate::jobs::huggingface as hf;
use crate::Source;
use system::error::{anyhow, Result};

pub async fn launch_spec(
    spec: &RunSpec,
    _source: &Source,
    run_id: &str,
    command: &str,
) -> Result<LaunchSpec> {
    let flavor = spec.flavor.clone().ok_or_else(|| {
        anyhow!(
            "--backend hf requires --flavor: t4-small, a10g-small/large, l4x1, \
             l40sx1, a100-large, h200, … (cpu-basic/cpu-upgrade for CPU). \
             Priced per minute on your Hugging Face account."
        )
    })?;
    let timeout_seconds = match &spec.timeout {
        Some(t) => hf::parse_timeout(t)?,
        None => 4 * 3600,
    };
    let namespace = hf::jobs_namespace(&hf::resolve_token()?).await?;
    let image = spec
        .image
        .clone()
        .unwrap_or_else(|| default_hf_image(&flavor));
    let labels = super::run_labels(spec, run_id);
    let submission = hf::JobSubmission {
        command: vec![
            "bash".to_string(),
            "-c".to_string(),
            format!(
                "{} {}",
                crate::OUTPUT_DIR_EXPORT,
                crate::snapshot_script("/orx-source/source.tar", command)
            ),
        ],
        docker_image: image,
        flavor,
        environment: HashMap::new(),
        secrets: HashMap::new(),
        timeout_seconds,
        labels,
    };
    Ok(LaunchSpec {
        kind: "hf_job".into(),
        target: Some(namespace),
        options: serde_json::to_value(submission)?,
    })
}

fn default_hf_image(flavor: &str) -> String {
    if flavor.starts_with("cpu") {
        "python:3.12".to_string()
    } else {
        "pytorch/pytorch:2.6.0-cuda12.4-cudnn9-runtime".to_string()
    }
}
