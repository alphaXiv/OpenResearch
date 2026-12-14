use std::collections::HashMap;

use crate::compute::api::RunSpec;
use crate::compute::SourceSnapshot;
use crate::jobs::{huggingface as hf, kubernetes as k8s};
use crate::local::git;
use store::{LaunchSpec, Store};
use system::error::{anyhow, Result};

const DEFAULT_MANIFEST: &str = ".orx/k8s.yaml";

pub fn settings_for(spec: &RunSpec) -> Result<k8s::K8sSettings> {
    let mut settings = k8s::load_settings()?.unwrap_or_default();
    if let Some(namespace) = crate::local::experiment_project_settings(&spec.exp_id)?.k8s_namespace
    {
        settings.namespace = namespace;
    }
    Ok(settings)
}

pub async fn launch_spec(
    spec: &RunSpec,
    source: &SourceSnapshot,
    run_id: &str,
    command: &str,
) -> Result<LaunchSpec> {
    if spec.flavor.is_some() {
        return Err(anyhow!(
            "--backend k8s has no flavors — the manifest on the experiment branch \
             (default {DEFAULT_MANIFEST}, or --manifest <path>) declares the resources."
        ));
    }
    if spec.image.is_some() {
        return Err(anyhow!(
            "--image doesn't apply to --backend k8s — set the image in the manifest."
        ));
    }
    let settings = settings_for(spec)?;
    let manifest_path = spec
        .manifest
        .clone()
        .unwrap_or_else(|| DEFAULT_MANIFEST.to_string());
    let timeout_seconds = match &spec.timeout {
        Some(t) => hf::parse_timeout(t)?,
        None => 4 * 3600,
    };
    let store = Store::open()?;
    let experiment = store
        .get_local_experiment(&spec.exp_id)?
        .ok_or_else(|| anyhow!("Local experiment {} not found.", spec.exp_id))?;
    let project = store
        .get_local_project(&experiment.project_id)?
        .ok_or_else(|| anyhow!("Local project {} not found.", experiment.project_id))?;
    let manifest = {
        let repo_path = project.repo_path.clone();
        let revision = source.revision.clone();
        let path = manifest_path.clone();
        tokio::task::spawn_blocking(move || -> Result<String> {
            git::file_at(std::path::Path::new(&repo_path), &revision, &path).map_err(|_| {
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
        script: crate::compute::gated_script("/tmp/orx-source/source.tar", command),
        run_token,
        env: HashMap::new(),
        timeout_seconds,
        labels: crate::local::run_labels(&spec.exp_id, run_id)?,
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
