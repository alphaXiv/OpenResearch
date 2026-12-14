use crate::store::LaunchSpec;
use system::error::{anyhow, Result};

pub fn launch_spec(args: &crate::ExpRunArgs, kind: &str) -> Result<LaunchSpec> {
    let backend = kind.trim_end_matches("_job");
    if args.flavor.is_some() {
        return Err(anyhow!("--backend {backend} does not take --flavor."));
    }
    if args.image.is_some() {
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
