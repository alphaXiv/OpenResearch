# OpenResearch (orx)

OpenResearch turns the coding agents a researcher already has (Claude Code, Codex, OpenCode and more) into research agents. A researcher chats with an agent inside a project; the agent edits code and runs each idea as an experiment on the laptop, a cluster or a cloud GPU, and the result comes back to the chat. We ship a desktop app, a web UI and the `orx` CLI underneath both.

## Rules that must hold

- **The user's machine owns their research.** Code, experiments, runs, logs and chats never go to openresearch.sh unless the user publishes a project. Anything new that leaves the machine is a product decision: ask first. The e2e suite fails on hosts that `listedEgress` in `e2e/src/outside.ts` doesn't name.
- **Loopback by default.** `orx up` binds 127.0.0.1 with no login, so it checks the Host of every request and the Origin of every request that changes state. Never weaken either check.
- **Agents are the user's own tools.** Never edit their agent or SSH configuration; pass what orx adds on the command line or in orx's own files. The two exceptions are the `orx` skill shim in OpenCode's skills folder and removing an OpenCode provider the user asked to remove.
- **Nothing is lost silently.** When orx cannot finish a turn, a queued message or a run, it says why and offers a way forward.
- **Don't write compatibility code by default.** Change internal code, types and UI freely, and delete the old path. Compatibility matters only where two builds meet:
  - **openresearch.sh and update manifests:** installed apps depend on these, so only add to them.
  - **Unfinished runs and kept agents:** a new build must be able to pick up what the previous one started.
  - **Laptop and remote:** if CI flags a breaking API change, avoid it or bump `DASHBOARD_PROTOCOL` on purpose.
  - **Settings:** don't rename or repurpose a saved field without a strong reason. If you do, migrate the old value so no user's choice is lost.
  - **The store:** change it with a numbered migration that keeps the user's data.

## Doing the task

- **Do what was asked, completely, and nothing else.** Keep the diff as small as the task allows. Report related problems you notice instead of fixing them.
- **Fix the cause.** If the same bug has other instances, list them and ask before widening the change.
- **Ask before a choice that is costly to undo:** a stored field, a file format, a command agents call, a new dependency.
- **Prefer less code.** Use what exists, inline one-caller helpers, and delete what your change makes dead.
- **Claim only what you saw.** Say what you tested and what you didn't.
- **Don't write or edit source comments** unless a human asks. Doc comments on clap types are the exception: they are the `orx --help` text.

## Errors

- **Don't swallow a failure someone could act on.** Show the user what they can fix, naming the path, host or command; log the rest. `ApiError` text reaches the user as is.
- **Unknown is not absent.** Failing to read or reach something is an error, never "missing", "stopped" or "signed out".
- **Never repeat a start that may have happened.** Inspect it instead: a second run can cost the user money. Never retry an authentication failure.

## Finding your way

`src/commands/` has one module per `orx` command: `up` is the server and its API, `app` the desktop window. Crates in `crates/` are named for what they own. The boundaries that aren't obvious:

- Other crates reach the agents only through `crates/agents`, never through one agent's crate.
- Child processes, home folders and HTTP clients go through `crates/system`, raw SQL lives only in `crates/store-sql`, and each crate queries only its own tables.
- `agent-skills/`, `SKILL.md` and `SYSTEM_PROMPT.md` are what orx tells its users' agents, compiled into the binary. They are not instructions for working on this repo.

Three `FROZEN.md` files are contracts between builds: `crates/orx-host-proto/` (files and wire formats on run hosts), `crates/orx-keep/` (kept agents and terminals) and `src/commands/app/` (the window and its server). Read the one you touch before changing its code.

## What breaks if you get it wrong

**State**

- Only `orx up` opens the store, one server per data directory. Every other command asks it over `/api`.
- Write transactions stay short and do no network I/O.
- Run output goes to files, never into the store.
- Never delete or replace the user's data until the new copy is proven complete.
- `~/.openresearch/env` reaches remote runs. A secret that must stay on this machine goes in the config directory.

**Chats and agents**

- Replay a prompt only if the agent never received it. Otherwise ask it to continue, or it may repeat work.
- A permission request that times out, errors or outlives its turn is denied, never allowed.
- Stop means stop: nothing starts a turn in a stopped chat until the user resumes it or writes to it.
- A restart hands running agents and terminals to the next server; a quit stops them. Acknowledge an agent's output only once it is saved.

**Runs**

- A run ships the experiment's recorded commit, never the working tree.
- Record a run before calling its backend. A run ends only on evidence, never on a timer or lost contact.
- A run's wrapper, not `orx up`, owns its process, so restarting or closing the app must not affect it.
- Delete remote files or release a machine only after the log is collected. Rentals are the exception: a cancel, an abandon, a failed setup or an expired grace period releases the machine even if the log is lost, so billing stops.
- Watcher models get a bounded digest that has passed the credential scan, never a whole log.

**Remote machines**

- After an SSH authentication failure, only the user's Connect logs in again. Automatic retries lock accounts.
- Tokens never go on a command line. The laptop lends a host its alphaXiv access token, never the refresh token, because two machines refreshing one sign-in retire each other's.
- On Slurm, never judge from the login node whether a job is alive. Trust its receipt, then the scheduler.

**Dashboard**

- GET handlers must not change state: the Origin check doesn't cover them.
- Serve project files through `src/commands/file_serve.rs`, which sandboxes them. They are untrusted content on the API's origin.
- A write route that changes rendered data needs an event or an entry in `ui/src/queries/invalidation.ts`.
- Work that waits on the network runs as a background operation the page polls, because WebKit drops a response after a minute of silence.

**Desktop and releases**

- Replace binaries by rename, never in place, and never under a running `orx up`.
- `orx app [link]` is called by every installed Windows launcher, so it can't change.
- Merging a version bump in `Cargo.toml` ships a release.

## Running it

`node dev.ts` runs a dev server per worktree on its own ports, so you can start it without asking.

```sh
node dev.ts [desktop]     # start; `desktop` also opens the app window (macOS only)
node dev.ts status --json # URLs, readiness, attached clients
node dev.ts logs api -n 100
node dev.ts restart       # needed after Rust edits; UI edits hot reload
node dev.ts --state NAME  # load a saved state; also --onboarding, --copy
node dev.ts save NAME | stop
```

If `status --json` shows attached clients, don't stop it or overwrite its data.

## UI

- Follow the skills in `.agents/skills/` (`orx-flows`, `orx-copy`, `orx-look`, `orx-testing`, `orx-accessibility`). `pnpm install` in `ui/` links them for Claude Code; otherwise read them as files.
- Text goes through Paraglide, with each key in every catalog in `ui/messages/`. Style with theme tokens, never raw colors.
- Try a visible change in the running app before calling it done. The desktop app doesn't render in Chromium, so say which platforms you didn't check.

## Checks

Run the ones your change touches:

```sh
cargo fmt --all
cargo clippy --all-targets --locked -- -D warnings
pnpm --dir ui typecheck
pnpm --dir ui lint
pnpm --dir ui lint:i18n
pnpm --dir ui lint:styles
pnpm --dir e2e typecheck
node e2e/lint.ts
node e2e/run.ts <spec>.spec.ts --workers=1
```

- **Tests live in `e2e/`.** Don't add unit tests. Before opening a PR, run the specs that cover what you changed; CI runs the full suite. Read [e2e/README.md](e2e/README.md) before writing one.
- **Never silence, loosen or skip a lint rule or a test.** Fix the code.
- **`cargo fmt` is the only formatter.** Don't run Prettier or reformat lines you didn't change.
- **Never run `docker` or `container:` jobs in `ci.yml`.** Blacksmith shares Docker's cache across the organization, so a job in this public repo can print private repos' images in public logs.

## Commits, issues and pull requests

- **Titles** start with `feat:` (a user-facing feature), `fix:` (a bug) or `chore:` (everything else), with no scope, in at most 50 characters. The release notes count them.
- **Descriptions** say why, what is surprising, and any choice that is costly to undo. Don't list the diff.
- **Credit** each model with `Assisted-by: <model>`, or the harness if you aren't told the model. Never add `Co-authored-by` or "Generated with" lines.
- **Before starting,** search open PRs and issues for the same work. If someone else is on it, stop and say so.
- **Visible changes** need screenshots or a short video in the PR, before and after for a fix. Look at each one before attaching it.
- **Never merge.** Hand the PR back once CI is green and every review comment is answered.
- **Show the user a GitHub comment before posting it,** unless they told you to post. Open it with a badge naming the model: `![comment written by Claude Opus 5](https://img.shields.io/badge/comment_written_by-Claude_Opus_5-8a63d2?style=flat-square)`.

If you can reach the ORX team in Linear, work that changes code has an issue there. Without asking, take the matching one or create one assigned to the user, and move it to In Progress before your first edit and In Review when the PR opens. Keep follow-ups in the same issue, put `Fixes <url>` in the PR, and link every issue you mention.
