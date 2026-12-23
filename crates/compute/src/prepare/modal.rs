use std::collections::HashMap;

use crate::backend::{LaunchSpec, RunSpec};
use crate::jobs::{huggingface as hf, modal};
use crate::Source;
use system::error::{anyhow, Result};

pub fn launch_spec(
    spec: &RunSpec,
    source: &Source,
    run_id: &str,
    command: &str,
) -> Result<LaunchSpec> {
    let flavor = spec.flavor.clone().ok_or_else(|| {
        anyhow!(
            "--backend modal requires --flavor: a Modal GPU (t4, l4, a10g, a100, \
             a100-80gb, l40s, h100, h200, or e.g. h100:2 for a count) — or cpu / cpu-large \
             for CPU-only. Priced per second on your Modal account."
        )
    })?;
    let resources = modal::resolve_flavor(&flavor);
    let timeout_seconds = match &spec.timeout {
        Some(t) => hf::parse_timeout(t)?,
        None => 4 * 3600,
    };
    let image = spec
        .image
        .clone()
        .unwrap_or_else(|| modal::default_image(resources.gpu.is_some()));
    let spec = modal::ModalJobSpec {
        script: format!(
            "{} {}",
            crate::OUTPUT_DIR_EXPORT,
            crate::gated_script("/tmp/orx-source.tar", command)
        ),
        image,
        gpu: resources.gpu,
        cpu: resources.cpu,
        memory: resources.memory,
        env: HashMap::new(),
        timeout_seconds,
        app: modal::run_app(run_id),
        tags: super::run_labels(spec, run_id),
        source_archive: Some(source.archive()?.path.clone()),
    };
    Ok(LaunchSpec {
        kind: "modal_job".into(),
        target: None,
        options: serde_json::to_value(spec)?,
    })
}
