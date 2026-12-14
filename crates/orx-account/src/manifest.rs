use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub format: u32,
    pub project: SharedProject,
    #[serde(default)]
    pub experiments: Vec<SharedExperiment>,
    #[serde(default)]
    pub runs: Vec<SharedRun>,
    #[serde(default)]
    pub chats: Vec<SharedChat>,
    #[serde(default)]
    pub skipped: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedProject {
    pub name: String,
    pub baseline_branch: String,
    pub run_command: Option<String>,
    pub paper_id: Option<String>,
    pub artifacts_dir: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedExperiment {
    pub id: String,
    pub parent_id: Option<String>,
    pub slug: String,
    pub branch: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub run_command: String,
    #[serde(default)]
    pub archived: bool,
    pub chat_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedRun {
    pub id: String,
    pub experiment_id: String,
    pub status: String,
    pub backend: Option<String>,
    pub flavor: Option<String>,
    pub command: String,
    pub commit: Option<String>,
    pub result_markdown: Option<String>,
    pub exit_code: Option<i64>,
    pub chat_id: Option<String>,
    #[serde(default)]
    pub log: bool,
    pub created_at: i64,
    pub ended_at: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedChat {
    pub id: String,
    pub title: Option<String>,
    pub harness: String,
    pub model: Option<String>,
    pub active_leaf_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}
