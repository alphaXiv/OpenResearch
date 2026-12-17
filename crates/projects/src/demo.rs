pub const PROJECT_SLUG: &str = "nanochat";
pub const SESSION_ID: &str = "chat_demo_nanochat_v1";
pub const FIGURE_SESSION_ID: &str = "chat_demo_nanochat_figures_v1";
pub const LITERATURE_SESSION_ID: &str = "chat_demo_nanochat_literature_v1";
pub const OWNER: &str = "openresearch-demo";
pub const REPO: &str = "nanochat";
pub const BRANCH: &str = "orx/cpu-apple-silicon-end-to-end-baseline";

pub(crate) fn session_start_ref(owner: &str, repo: &str, session_id: &str) -> Option<&'static str> {
    (owner == OWNER
        && repo == REPO
        && matches!(
            session_id,
            SESSION_ID | FIGURE_SESSION_ID | LITERATURE_SESSION_ID
        ))
    .then_some(BRANCH)
}
