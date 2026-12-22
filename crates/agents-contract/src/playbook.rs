pub const PLAYBOOK_REL: &str = ".openresearch/agent/autoresearch-local.md";

pub const CLAUDE_SKILL: &str = r#"---
name: orx
description: Drive ML research with OpenResearch's `orx` CLI. Use whenever the user works on or asks about an OpenResearch project, runs experiments or auto-research, or mentions orx or OpenResearch.
---

# OpenResearch (`orx`)

Run `orx skill` for the current CLI guide and list of skills.
"#;

pub const CODEX_PROMPT: &str = r#"Drive automated ML research on OpenResearch using the `orx` CLI.

Run `orx skill` for the current CLI guide and list of skills.

Research goal:
$ARGUMENTS
"#;

pub fn skills_changed(started: Option<u64>, current: Option<u64>) -> bool {
    current.is_some() && current != started
}
