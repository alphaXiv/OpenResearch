use orx_compute::trackio::{self, RunMetrics};

use crate::error::Result;
use crate::store::Store;

#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[schemars(rename = "TrackioAnswer")]
pub struct Answer {
    pub runs: Vec<RunReport>,
}

#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[schemars(rename = "TrackioRunReport")]
pub struct RunReport {
    pub report: RunMetrics,
    pub target: trackio::Target,
}

pub fn tracker(
    store: &Store,
    project: crate::store::model::LocalProject,
) -> Result<trackio::ProjectTracker> {
    let variables = store.project_env(&project.id)?;
    Ok(trackio::project_for(
        project.slug,
        variables
            .into_iter()
            .map(|var| (var.key, var.value))
            .collect(),
    ))
}
