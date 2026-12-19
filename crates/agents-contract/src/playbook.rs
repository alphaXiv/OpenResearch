pub const PLAYBOOK_REL: &str = ".openresearch/agent/autoresearch-local.md";

pub const CLAUDE_SKILL: &str = r#"---
name: orx
description: Drive ML research with OpenResearch's `orx` CLI. Use whenever the user works on or asks about an OpenResearch project, runs experiments or auto-research, or mentions orx or OpenResearch.
---

# OpenResearch (`orx`)

You drive OpenResearch through the `orx` command-line tool. The authoritative
operating manual is bundled inside the CLI, so **load it at the start of every
session** instead of relying on this file or prior memory.

## 1. Load the bundled guide

```bash
orx skill
```

This prints the current manual followed by a **bundled index of modules**, each
with when to load it. Read it before taking any action, then run
`orx skill <name>` for the module that matches the task (e.g.
`orx skill experiment-tree`, `orx skill compute`).

## 2. Carry out the user's research goal

Follow the auto-research loop from the guide: create the baseline experiment
first when the project is empty, branch variants off it, fill the user's available
GPU capacity with useful parallel runs, wait on completions, and analyze each result before deciding
to repair, refill, promote, or review the direction.

Local research commands do not require an OpenResearch login. If a managed
compute or account command reports `Not logged in`, ask the user to run
`orx login`.
"#;

pub const CODEX_PROMPT: &str = r#"Drive automated ML research on OpenResearch using the `orx` CLI.

Start by running `orx skill` to load the current operating manual and its
bundled index of modules. Always read it
at the start of a session rather than relying on memory. Pull up a
module's detail with `orx skill <name>` (e.g. `orx skill experiment-tree`,
`orx skill compute`).

Then carry out the user's research goal, following the auto-research loop from that
guide: create the baseline experiment first when the project is empty, branch
variants off it, fill the available GPU capacity with useful parallel runs, wait on completions, and
analyze each result before deciding to repair, refill, promote, or review the direction.

Local research commands do not require an OpenResearch login. If a managed
compute or account command reports `Not logged in`, ask the user to run
`orx login`.

Research goal:
$ARGUMENTS
"#;

pub fn skills_changed(started: Option<u64>, current: Option<u64>) -> bool {
    current.is_some() && current != started
}
