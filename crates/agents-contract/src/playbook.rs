pub const PLAYBOOK_REL: &str = ".openresearch/agent/autoresearch-local.md";

pub fn skills_changed(started: Option<u64>, current: Option<u64>) -> bool {
    current.is_some() && current != started
}
