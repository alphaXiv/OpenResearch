---
name: openresearch-cli
description: Use the `orx` CLI to run local OpenResearch projects from a terminal — create experiment branches, launch and supervise compute, inspect logs and evidence, and manage the experiment tree. Read this before driving `orx` programmatically.
---

# OpenResearch CLI (`orx`)

`orx up` owns projects, experiment branches and runs in a local Git repository
and database. Read and edit a node's code with normal tools in its worktree
(`orx-git`).

Run `orx up` to create or import a project in the dashboard. Find prior work
with `orx project view --all` and create a baseline or child experiment with
`orx create-experiment`. Read `orx skill compute` before launching.

Use `--help` on any command. Read a module with `orx skill <name>` or a
reference with `orx skill <name>/<reference>`.

Local commands need no sign-in. When a compute or account command reports
`Not logged in`, ask the user to run `orx login`.
