# OpenResearch (orx)

OpenResearch turns the coding agents a researcher already has (Claude Code, Codex, OpenCode, and more) into capable research agents. A researcher chats with an agent inside a project; the agent edits the code and runs each idea as an experiment: a commit, run on the laptop, a lab cluster or a cloud GPU, whose result comes back to the chat that asked. Logs, metrics and the figures and reports the agent writes stay on the researcher's own machines as the project's artifacts, each tied to the commit that produced it. We ship a desktop app for every platform, a web UI over `orx`, the CLI underneath it. Agents call `orx` directly to run the experiment loop, instructed by `./SKILL.md` and `./SYSTEM_PROMPT.md`.

| Path | Owns |
| --- | --- |
| `src/commands/` | One module per `orx` command; `up` is the server and its API, `app` the window. |
| `src/local/` | Papers. |
| `crates/chats/` | Chats: messages, the queue, attachments, swarms, delegation, forks, run notices, status reports and the agent playbook. |
| `crates/turns/` | The turn loop: launch, steering, permissions and the Claude permission bridge, checkpoints, compaction, interrupts, restart adoption. |
| `crates/projects/` | Projects and Git, worktrees, artifacts, skills, LaTeX and Overleaf, GitHub. |
| `crates/agents/`, `crates/agents-*/` | The agents. `agents-contract` holds the agent API, `agents-shared` what several agents share, and `agents-codex`, `agents-claude`, `agents-opencode`, `agents-cursor`, `agents-acp` and `agents-antigravity` one agent each with its spec, adapter and process host, home, detection, sign-in and installs. `agents` is the registry over them and the only one other crates import. |
| `crates/runs/`, `crates/orx-host*`, `crates/host-binary/` | The run engine in `orx up` with its monitor, watcher, run logs, views and spend, and the `orx-host` binary that runs jobs on hosts, embedded in release builds. |
| `crates/compute/` | Backend clients (`jobs/`), the backend contract and its adapters. |
| `crates/remote/` | SSH transport and the auth breaker, saved hosts, connection sharing, the SSH service, the remote workspace gateway. |
| `crates/keep/` | Holding agent and terminal children across server restarts through `orx-keep` keepers. |
| `crates/store/`, `crates/store-sql/` | The SQLite store and its migrations. Each crate owns its tables: their Diesel schema is generated into that crate's private `db/` module, beside its queries in the Diesel DSL. `store-sql` holds the only raw SQL: pragmas, the legacy import and the query nodes Diesel lacks, and Clippy rejects raw SQL anywhere else. |
| `crates/api/` | The `Command` trait every typed route implements, and the shared error types. |
| `crates/system/` | Paths, settings, processes, locks, keychain, shell environment and Git plumbing every crate shares. |
| `crates/user-env/` | The only crate allowed the calls `clippy.toml` bans elsewhere: child processes built with the user's shell environment, home folders and HTTP clients. `system` re-exports them. |
| `crates/account/` | Everything sent to openresearch.sh, alphaXiv and paper APIs: credentials, the clients, telemetry, update checks and downloads. |
| `src/config.rs` | Settings and the synced environment. |
| `src/updates*` | Applying self-updates for the CLI and the desktop apps. |
| `ui/` | The dashboard: React, TanStack Router and Query, Paraglide messages. |
| `agent-skills/`, `SKILL.md`, `SYSTEM_PROMPT.md` | What orx tells agents, compiled into the binary; `node scripts/agent-surface.mjs` maps it. |
| `macos/`, `windows/`, `linux/`, `demo/` | Packaging and the onboarding demo. |

## Rules that matter most

- **The user's machine owns their research.** Code, experiments, runs, logs and chats never go to openresearch.sh unless the user publishes a project. Anything new that leaves the machine is a product decision: add it to the storage essay's list or don't ship it.
- **Every shipped version stays out there.** Old apps stay open for days, files and runs outlive the build that wrote them, and openresearch.sh serves every client in the wild. Settings, run descriptors and the wire protocols between builds only grow: add fields, never rename or repurpose one. The store is the exception: only the server opens it, so a numbered migration may reshape it ([storage](arc/storage.md#the-store)). A laptop and its remotes connect across builds of one dashboard protocol, which only a deliberate break bumps ([remote](arc/remote.md#one-protocol-on-both-ends)), so the remote's `/api` grows like the local one. Compatibility code is for shipped contracts; an unmerged change has no users.
- **Loopback by default.** `orx up` binds 127.0.0.1 with no login, checks the Host of every request and the Origin of every request that changes state. Remote access goes over SSH; `orx up --host 0.0.0.0` is the user's explicit opt-in to a trusted private network.
- **Agents are the user's own tools.** orx runs them in home directories it prepares, reusing the user's sign-in, and never edits their agent configuration beyond the exceptions [agents](arc/agents.md#isolation) records.
- **Nothing is lost silently.** When orx cannot finish a turn, a queued message or a run, it records why and offers the way forward.

## Doing the task

- **Do the whole task.** Finish what was asked on every surface it reaches: a new backend or agent gets the setup flow and the logo its siblings have, and a feature that works in one view works wherever that thing appears. An issue does not bound the scope, and each review finding is fixed or gets its own issue. If the work should split, propose the split and let the user choose.
- **Fix the class, not the case.** When a bug is one instance of a pattern, fix it where every caller passes and check each site. A change that replaces a mechanism deletes the old one in the same change.
- **Raise the expensive choice first.** Before building on a choice that is costly to undo (how two views share one piece of UI, the shape of a command agents call, a file format or a stored field), name it to the user and get a yes.
- **Claim only what you saw.** Before saying something works, watch it work in the app or read it in the CI log, and say what you didn't check.
- **What works on one platform works on the others.** A menu item, shortcut, window control, drag or path built and seen on one OS has its counterpart on Windows, macOS and Linux, or the PR says why not.
- **Walk the failure paths.** For each step a feature takes, know what happens when it fails, when orx restarts in the middle, in a remote workspace, against an older peer, and while the CLI or an agent writes the same state. Each has an answer in the code or in the PR.

## Errors

- **Every failure reaches someone who can act on it.** One the user can fix becomes a message where they are looking ([orx-copy](.agents/skills/orx-copy/SKILL.md), "Errors"); one only a developer can fix is logged with its context. Discard an error (`let _ =`, `.ok()`, `unwrap_or_default()`, `.catch(() => {})`) only for best-effort work whose failure no one would notice: telemetry, a cache, a refresh that will run again. Never silence a lint rule to do it.
- **Unknown is not absent.** Failing to read, parse, reach or inspect something is reported as that, never treated as missing, empty, stopped or signed out.
- **Each cause gets its own error,** raised where the cause is known and carrying the specific thing: the path, host, command or status (`.with_context(|| …)`). Never one generic message for several causes.
- **The API's message is the user's message.** `ApiError` sends `{"error": …}` and the UI shows it as is, so write it for the user; 4xx when the request or the user's setup is at fault, 5xx when orx is.
- **Recover only what is safe to repeat.** Retry an idempotent step with backoff and a bound; never retry an authentication failure ([remote](arc/remote.md#transport-and-the-auth-breaker)); never repeat a start that may have happened, inspect it instead ([experiments](arc/experiments.md)).
- **Agents read errors too.** A message `orx` prints or writes into a chat names the specific thing and the command that fixes it, since an agent may act on it without the user.
- **Test each cause a user can hit,** not only the success path.

## A run in one breath

A message reaches `orx up`, which starts or reuses the chat's agent in the chat's own worktree, with orx's playbook, skills and the `orx` CLI on its `PATH`. The agent commits and runs `orx exp run`: the dashboard archives the experiment's commit and submits it to a backend. The engine watches it and delivers results to the chat that asked. The page follows it through one event stream. See [the engine](arc/experiments.md#the-engine).

## Architecture

These documents introduce how the pieces of OpenResearch fit together: the reasons, invariants and boundaries a reader can't recover from the code. Exact behavior, numbers, flags, UI states and per-agent quirks live in the code. Read these before planning a change to a component. A change edits one only when it makes something the document says untrue, which is a deliberate architecture change the PR names; when an ordinary fix seems to need a doc edit, the detail belongs in the code or the commit.

- [Where state lives](arc/storage.md): directories, the store, locks, egress.
- [Chats and agents](arc/agents.md): harnesses, isolation, permissions, recovery.
- [Experiments and compute](arc/experiments.md): snapshots, backends, the run engine.
- [Remote machines](arc/remote.md): the persistent host, `orx-host` and SSH transport.
- [The dashboard](arc/dashboard.md): the guard, live state, the React app.
- [The desktop app and releases](arc/desktop.md): app mode, updates, shipping.
- [Surviving restarts](arc/restarts.md): keepers, checkpoints, handing work to the next server.

## Running it

Run `pnpm --dir ui gallery` to open the standalone run strip gallery at `/gallery.html`.

`node dev.ts` runs a dev server per worktree, allocating ports for you.

```sh
node dev.ts [desktop] # start; `desktop` also opens the app window
node dev.ts status --json # URLs, readiness, attached terminals
node dev.ts logs api -n 100 # api, web, app or build output
node dev.ts restart # rebuild Rust and restart the backend
node dev.ts --state NAME # load a saved state; also --onboarding, --copy
node dev.ts save NAME | stop
```

It automatically coordinates with a user's running copy of it, so you can run it without asking. It starts from an empty state that has finished onboarding; `--onboarding`, `--state` and `--copy` start elsewhere. UI edits hot reload, Rust edits need the `restart` command. If `status --json` shows attached clients, don't stop it or overwrite the user's data.

Test a UI change the way a user meets it: from its entry point (a tile, a menu, an onboarding step) to the result, then the idle and empty states, both themes, a resize, Back and Escape. Use real agents where the change touches them; a cheap model is fine. A browser at the web URL is for iterating. The desktop app renders in WKWebView, WebKitGTK or WebView2, which break differently from Chromium, so check a visible change in the app window (`desktop`, macOS only; it puts a window on the user's screen) and on every other platform you can reach.

## Checks

Pull requests run the checks the changed files need: `cargo fmt --all`, `cargo clippy --all-targets --locked -- -D warnings` (also on Windows and with `--features desktop` on Linux); in `ui/`, `pnpm typecheck`, `pnpm lint` (Oxlint), `pnpm build`, and `node ui/scripts/check-i18n.mjs` and `node ui/scripts/check-styles.mjs`, which run locally as `pnpm lint:i18n` and `pnpm lint:styles`; `pnpm --dir e2e typecheck`; actionlint and zizmor. When the Rust code, `ui/`, `e2e/` or the CI files change, they also run `node e2e/run.ts` ([e2e/README.md](e2e/README.md)). `main` merges through a merge queue, which repeats the same checks on the queued result. `cargo fmt` is the only formatter: never run another, such as Prettier, and never reformat lines you didn't change. Release builds embed `ui/dist`: run `pnpm build` in `ui/` before `cargo build --release`.

CI runs on Blacksmith runners in the `alphaXiv` GitHub organization. Do not run `docker` or `container:` jobs in `.github/workflows/ci.yml` unless org-wide Blacksmith Docker container caching is disabled or isolated from private repos first: Blacksmith shares `/var/lib/docker` across all repositories in an organization, so invoking Docker on a public repo mounts images from private `alphaXiv` repos and prints them in public logs. Use repo-scoped `useblacksmith/stickydisk` mounts instead (with `commit` enabled only on `push` to `refs/heads/main`).

Lint rules have no exceptions. Never add a comment or attribute that silences one (`oxlint-disable`, `#[allow]`, `#[expect]`, `cfg_attr(…, allow(…))`), and never loosen, skip or turn off a rule to get a change through: fix the code so it passes.

## Tests

- The only test suite is `e2e/`: Playwright journeys against the real `orx up` and dashboard. It runs on pull requests and again in the merge queue. On the OpenResearch team (you can reach the ORX team in Linear), prefer CI over running `e2e` locally: make sure the fast checks (`fmt`, `clippy`, `ui/` checks, `pnpm --dir e2e typecheck`, `node e2e/lint.ts`) and your own verification of the change are solid, and let CI run the suite. Only run a targeted spec locally (`node e2e/run.ts <spec>.spec.ts --workers=1`) when you add or edit a spec in `e2e/tests/`, are reproducing a CI failure, or the user asks — never run the full suite locally. Outside the team, run the relevant spec(s) locally with `node e2e/run.ts <spec>.spec.ts` when a change touches what a journey covers. Don't add unit tests; extend a spec in `e2e/tests/` or add one for a distinct journey.
- Fake only what orx doesn't own: agent CLIs, ssh, cloud APIs, openresearch.sh, the network. Never replace an orx function with a reimplementation.
- `e2e/` coordinates turns and local runs through `agent.script` and `runs.script` holds (`reached`/`release`), fails passing tests on uncaught `pageerror`s in pages watched by the shared `page` fixture, and rejects `mkfifo`, fixed sleeps (`waitForTimeout`, `timers/promises`, `new Promise` + `setTimeout`, and `setTimeout(` in source strings), `route.fulfill` and `.shots`/`ORX_E2E_SHOTS` captures in `e2e/lint.ts`. Background poll, retry and lease timers go through `system::clock::paced` so e2e can speed them up.
- A few release-only checks stay in Rust and run from the release workflows: `tests/packaged_host.rs`, the embedded host digest test in `crates/host-binary/src/lib.rs` and the production telemetry contract in `src/telemetry.rs`.

## Code

- Fewer moving parts. Add a helper, field, type or abstraction only when it removes real duplication or encodes an invariant; inline one-caller helpers; derive values instead of storing copies; delete dead code on the way.
- Use what exists before adding: the platform API before a native bridge, `createDialogs` in `ui/src/dialog.tsx` before any other dialog, the primitives in `ui/src/components/ui/` before new ones, a sibling's flow before a new one. A new dependency, or a diff that only adds, needs its reason in the PR.
- UI work follows the skills in `.agents/skills/`: `orx-flows`, `orx-copy`, `orx-look`, `orx-testing`, `orx-accessibility`. `pnpm install` in `ui/` links them for Claude Code; a harness without skills reads them as files.
- UI text goes through Paraglide, with each new key in every catalog in `ui/messages/`. Style with theme tokens (`bg-background`, `text-subtext`), never raw colors.
- Comments on source code should not be written or edited by an agent. A human should explicitly ask for either of those. One exception: an agent may write and edit doc comments on clap types (anything deriving `Parser`, `Subcommand`, `Args` or `ValueEnum`), because they are `orx --help` text, not comments.

## Commits, issues and pull requests

Before you commit, open an issue or pull request, or comment on GitHub, it's required for you to follow the rules in [arc/contributing.md](arc/contributing.md). For example, you MUST NOT add `Co-authored-by` to your commits, instead following the rules in that document.

On the OpenResearch team (you can reach the ORX team in Linear), follow [Linear](arc/contributing.md#linear) before the first edit, without asking.
