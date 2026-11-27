pub mod boxd;
pub mod hf;
pub mod k8s;
pub mod localrun;
pub mod modal;
pub mod openresearch;
pub mod ray;
pub mod slurm;
pub mod ssh;
pub mod vercel;

use crate::api::RunSpec;

fn run_labels(spec: &RunSpec, run_id: &str) -> std::collections::HashMap<String, String> {
    std::collections::HashMap::from([
        ("or_run".to_string(), run_id.to_string()),
        ("or_experiment".to_string(), spec.exp_id.clone()),
        ("or_project".to_string(), spec.project.id.clone()),
    ])
}
