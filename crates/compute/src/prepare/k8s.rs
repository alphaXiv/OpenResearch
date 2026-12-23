use std::collections::HashMap;

use crate::backend::{LaunchSpec, RunSpec};
use crate::jobs::{huggingface as hf, kubernetes as k8s};
use crate::Source;
use system::error::{anyhow, Result};

const DEFAULT_MANIFEST: &str = ".orx/k8s.yaml";

pub fn settings_for(spec: &RunSpec) -> Result<k8s::K8sSettings> {
    let mut settings = k8s::load_settings()?.unwrap_or_default();
    if let Some(namespace) = spec.project.k8s_namespace.clone() {
        settings.namespace = namespace;
    }
    Ok(settings)
}

pub async fn launch_spec(
    spec: &RunSpec,
    source: &Source,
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
    let manifest = {
        let repo_path = spec.project.repo_path.clone();
        let revision = source.revision.clone();
        let path = manifest_path.clone();
        tokio::task::spawn_blocking(move || -> Result<String> {
            system::git::run(
                Some(std::path::Path::new(&repo_path)),
                &["show", &format!("{revision}:{path}")],
            ).map_err(|_| {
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
        script: format!(
            "{} {}",
            crate::OUTPUT_DIR_EXPORT,
            crate::gated_script("/tmp/orx-source/source.tar", command)
        ),
        run_token,
        env: HashMap::new(),
        timeout_seconds,
        labels: super::run_labels(spec, run_id),
        pod_env: Vec::new(),
        source_archive: source.archive()?.path.clone(),
    };
    let mut options = serde_json::to_value(spec)?;
    options["context"] = serde_json::json!(settings.context);
    Ok(LaunchSpec {
        kind: "k8s_job".into(),
        target: Some(settings.namespace),
        options,
    })
}
