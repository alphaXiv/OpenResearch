use crate::compute::api::RunSpec;
use store::LaunchSpec;
use system::error::{anyhow, Result};

pub fn launch_spec(spec: &RunSpec, kind: &str) -> Result<LaunchSpec> {
    let backend = kind.trim_end_matches("_job");
    if spec.flavor.is_some() {
        return Err(anyhow!("--backend {backend} does not take --flavor."));
    }
    if spec.image.is_some() {
        return Err(anyhow!(
            "--image doesn't apply to --backend {backend} — the controller uses this machine's own environment."
        ));
    }
    Ok(LaunchSpec {
        kind: kind.into(),
        target: None,
        options: serde_json::json!({}),
    })
}
