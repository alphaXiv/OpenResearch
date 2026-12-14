pub const PROJECT_ID: &str = "demo_nanochat_v1";
pub const SESSION_ID: &str = "chat_demo_nanochat_v1";
pub const FIGURE_SESSION_ID: &str = "chat_demo_nanochat_figures_v1";
pub const LITERATURE_SESSION_ID: &str = "chat_demo_nanochat_literature_v1";
pub const OWNER: &str = "openresearch-demo";
pub const REPO: &str = "nanochat";
pub const BRANCH: &str = "orx/cpu-apple-silicon-end-to-end-baseline";

pub fn session_start_ref(owner: &str, repo: &str, session_id: &str) -> Option<&'static str> {
    (owner == OWNER
        && repo == REPO
        && matches!(
            session_id,
            SESSION_ID | FIGURE_SESSION_ID | LITERATURE_SESSION_ID
        ))
    .then_some(BRANCH)
}

const TURN_CONTEXT: &str = r#"<openresearch-demo-evidence>
This is a recorded OpenResearch demo run. The project's Artifacts/evidence directory contains real checkpoint metadata, the trained tokenizer, structured training and evaluation metrics, the final inference transcript, and run-manifest.json. To reduce the bundled demo project's download size, the multi-gigabyte model checkpoints, optimizer states, datasets, and environment are intentionally not included; the manifest records their original paths, sizes, hashes, and omission status. Do not search for or claim access to omitted files. Before proposing work that requires model weights, explain that the weights must be regenerated or downloaded. When the user asks you to choose an autonomous follow-up, prefer an analysis supported by the bundled evidence unless they explicitly ask to regenerate or download the weights.
</openresearch-demo-evidence>"#;

pub fn turn_context(project_id: &str) -> Option<&'static str> {
    (project_id == PROJECT_ID).then_some(TURN_CONTEXT)
}
