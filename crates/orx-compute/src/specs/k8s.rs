use std::collections::HashMap;

use crate::api::LaunchSpec;
use crate::error::{anyhow, Result};
use crate::jobs::{huggingface as hf, kubernetes as k8s};
use crate::source::SourceSnapshot;

const DEFAULT_MANIFEST: &str = ".orx/k8s.yaml";

pub fn settings_for(args: &crate::api::RunSpec) -> Result<k8s::K8sSettings> {
    let mut settings = k8s::load_settings()?.unwrap_or_default();
    if let Some(namespace) = args.k8s_namespace.clone() {
        settings.namespace = namespace;
    }
    Ok(settings)
}

pub async fn launch_spec(
    args: &crate::api::RunSpec,
    source: &SourceSnapshot,
    run_id: &str,
    command: &str,
) -> Result<LaunchSpec> {
    if args.flavor.is_some() {
        return Err(anyhow!(
            "--backend k8s has no flavors — the manifest on the experiment branch \
             (default {DEFAULT_MANIFEST}, or --manifest <path>) declares the resources."
        ));
    }
    if args.image.is_some() {
        return Err(anyhow!(
            "--image doesn't apply to --backend k8s — set the image in the manifest."
        ));
    }
    let settings = settings_for(args)?;
    let manifest_path = args
        .manifest
        .clone()
        .unwrap_or_else(|| DEFAULT_MANIFEST.to_string());
    let timeout_seconds = match &args.timeout {
        Some(t) => hf::parse_timeout(t)?,
        None => 4 * 3600,
    };
    let project_id = args
        .project_id
        .as_deref()
        .ok_or_else(|| anyhow!("Local experiment {} not found.", args.experiment_id))?;
    let repo = args
        .repo
        .clone()
        .ok_or_else(|| anyhow!("Local project {project_id} not found."))?;
    let manifest = {
        let revision = source.revision.clone();
        let path = manifest_path.clone();
        tokio::task::spawn_blocking(move || -> Result<String> {
            repo.file_at(&revision, &path).map_err(|_| {
                    anyhow!(
                        "No manifest at '{path}' in committed revision {revision} — write one \
                         and commit it before running. Pass --manifest <path> if it lives elsewhere."
                    )
                })
        })
        .await
        .map_err(|e| anyhow!("git task failed: {e}"))??
    };
    let run_token = run_id
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(10)
        .collect::<String>();
    let spec = k8s::ManifestSpec {
        manifest,
        script: crate::source::gated_script("/tmp/orx-source/source.tar", command),
        run_token,
        env: HashMap::new(),
        timeout_seconds,
        labels: args.labels(run_id)?,
        pod_env: Vec::new(),
        source_archive: source.path.clone(),
    };
    let mut options = serde_json::to_value(spec)?;
    options["context"] = serde_json::json!(settings.context);
    Ok(LaunchSpec {
        kind: "k8s_job".into(),
        target: Some(settings.namespace),
        options,
    })
}
