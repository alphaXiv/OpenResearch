# OpenResearch (orx)

OpenResearch is a desktop app, web UI and CLI (`orx`) that lets a researcher's own coding agents (Claude Code, Codex, OpenCode and more) run experiments on their laptop, a cluster or cloud GPUs.

## Rules that must hold

- **The user's machine owns their research.** Code, experiments, runs, logs and chats never go to openresearch.sh unless the user publishes a project. Anything new that leaves the machine is a product decision: ask first.
- **`orx up` has no login.** Never bind beyond 127.0.0.1 by default or weaken its Host and Origin checks.
- **Agents are the user's own tools.** Never edit their agent configuration unless the user asks; pass what orx adds on the command line or in orx's own files.
- **Don't write compatibility code by default.** Change internal code, types and UI freely. Compatibility matters where two builds meet:
  - **openresearch.sh and update manifests:** installed apps depend on these, so only add to them.
  - **Unfinished runs and kept agents:** a new build must be able to pick up what the previous one started. The reverse has no test: in a run's stored files, make new fields optional and never rename a file whose presence decides whether a run may start.
  - **Settings and the store:** migrate saved data so no user loses any.
- **Don't swallow a failure someone could act on.** `ApiError` text is shown to the user as is.
- **Unknown is not absent.** Failing to read or reach something is an error, never "missing", "stopped" or "signed out".

## Doing the task

- Report related problems you notice. If you identify a poorly designed abstraction, a module that is too large, or an interface that is too wide, flag it to the user. Code quality is critical.
- **Ask before a choice that is costly to undo:** a stored field, a file format, a command agents call, a new dependency.
- **Prefer less code.** Use what exists and delete what your change makes dead.
- **Name functions so a reader knows what they do** without opening them.
- **Say what you tested and what you didn't.**
- **Don't write or edit source comments** unless a human asks, except doc comments on clap types: they are the `orx --help` text.
- **Don't write tests** unless a human explicitly asks. Every test must be end to end: it drives the app in a browser and checks the result on screen.
- **For UI work,** follow the `orx-*` skills in `.agents/skills/`; read them as files if they aren't loaded.

## Where run code goes

A run is handled by two programs: `orx` on the user's machine, and `orx-host`, a small binary orx starts on the machine doing the run. The `supervisor` crate builds `orx-host`; the program keeps its name because `crates/keeper/FROZEN.md` fixes it.

- **`compute`** is orx's side: choosing, setting up and signing in to a backend, and launching, observing and stopping its jobs.
- **`supervisor`** is the other side: anything that must keep working while orx is closed (`wrap`) or answers orx from that machine (`serve`). It is only a program, so no crate depends on it.
- **`supervisor-shared`** is what both need: the messages between them, a run's folder and processes, its log, signals and usage. It ends up in `orx-host`, which must stay under 8 MiB, so keep its dependencies few.
- **`supervisor-binary`** finds the `orx-host` build that fits a machine.

SSH has two uses, so it has its own crate: **`ssh`** is everything about reaching a host, from the user's saved hosts to the shared connection and its logins. `compute` and `runs` use it for runs on SSH hosts, and **`remote-app`** uses it for `orx up --remote`, which opens the orx on another machine in this one's window.

Agents and terminals outlive orx the same way: **`keeper`** is the background process that holds one, and **`keeper-client`** is orx's code for starting and reconnecting to it.

## Running and checking

`node scripts/dev.ts` runs a dev server per worktree on its own ports, so you can start it without asking; `node scripts/dev.ts --help` lists the rest. Run `node scripts/dev.ts restart` after Rust edits. If `node scripts/dev.ts status --json` shows attached clients, don't stop it or overwrite its data.

Run the checks your change touches:

```sh
cargo fmt --all && pnpm lint:rust
pnpm --dir ui build && pnpm lint
pnpm --dir e2e typecheck && node e2e/run.ts <spec>.spec.ts
```

- **Tests live in `e2e/`.** Run only the specs that cover your change; CI runs the full suite.
- **Lint rules live in one place per language:** `oxlint.config.ts` with our own rules in `scripts/oxlint-rules/`, and `Cargo.toml` with `scripts/ast-grep-rules/` for Rust. Install the tools with `pnpm install` in the root, `ui/` and `e2e/`.
- **Never silence, loosen or skip a lint rule or a test.**
- **Don't run Prettier** or reformat lines you didn't change.
- **Never run `docker` or `container:` jobs in `ci.yml`.** Blacksmith's shared Docker cache can print private repos' images in this public repo's logs.

## Commits, issues and pull requests

- **Titles** start with `feat:` (user-facing), `fix:` or `chore:` (everything else), with no scope, in at most 50 characters.
- **Descriptions**: List load-bearing changes.
- **Credit** each model with `Assisted-by: <model>`, or the harness if you aren't told the model. Never add `Co-authored-by` for an agent, or "Generated with" lines.
- **Before starting,** search open PRs and issues for the same work. If someone else is on it, stop and say so.
- **Visible changes** need before and after screenshots or a short video in the PR.
- **Never merge.** Hand the PR back once CI is green and every review comment is answered.
- **Do not ship a version bump** unless explicitly instructed to.
- **Show the user a GitHub comment addressed to a person before posting it,** unless they told you to post. Reply to review bots without asking. Open every comment with a badge naming your model: `![comment written by Claude Opus 5](https://img.shields.io/badge/comment_written_by-Claude_Opus_5-8a63d2?style=flat-square)`.

If you can reach the ORX team in Linear, code changes need an issue there. Without asking, take the matching one or create one assigned to the user, move it to In Progress before your first edit and In Review when the PR opens, and put `Fixes <url>` in the PR. Keep follow-ups in the same issue.
