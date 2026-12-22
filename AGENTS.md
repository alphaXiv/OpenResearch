# OpenResearch (orx)

OpenResearch turns the coding agents a researcher already has (Claude Code, Codex, OpenCode and more) into research agents. A researcher chats with an agent inside a project; the agent edits code and runs each idea as an experiment on the laptop, a cluster or a cloud GPU, and the result comes back to the chat. We ship a desktop app, a web UI and the `orx` CLI underneath both.

## Rules that must hold

- **The user's machine owns their research.** Code, experiments, runs, logs and chats never go to openresearch.sh unless the user publishes a project. Anything new that leaves the machine is a product decision: ask first, then list it in [storage](arc/storage.md).
- **Loopback by default.** `orx up` binds 127.0.0.1 with no login, so it checks the Host of every request and the Origin of every request that changes state. Never weaken either check.
- **Agents are the user's own tools.** Never edit the user's agent configuration beyond the exceptions in [agents](arc/agents.md#isolation).
- **Nothing is lost silently.** When orx cannot finish a turn, a queued message or a run, it says why and offers a way forward.
- **Don't write compatibility code by default.** Change internal code, types and UI freely, and delete the old path. Compatibility matters only where two builds meet:
  - **openresearch.sh and update manifests:** installed apps depend on these, so only add to them.
  - **Unfinished runs and kept agents:** a new build must be able to pick up what the previous one started.
  - **Laptop and remote:** if CI flags a breaking API change, avoid it or bump `DASHBOARD_PROTOCOL` on purpose ([remote](arc/remote.md#one-protocol-on-both-ends)).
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

Before changing how a component works, read its document: [storage](arc/storage.md), [chats and agents](arc/agents.md), [experiments and compute](arc/experiments.md), [remote machines](arc/remote.md), [the dashboard](arc/dashboard.md), [desktop and releases](arc/desktop.md), [restarts](arc/restarts.md). Edit one only when your change makes it untrue.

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

Before you commit, open an issue or pull request, or comment on GitHub, read and follow [arc/contributing.md](arc/contributing.md). If you can reach the ORX team in Linear, follow its [Linear](arc/contributing.md#linear) section before your first edit.
