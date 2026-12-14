# Reorganizing orx into layered crates

Status: proposal, decisions agreed with the maintainer on 2026-12-14. Measured on `origin/main` @ 0f6ac920.

## The answer

Split the one 176k-line `openresearch-cli` crate into eleven workspace crates, each allowed to use only the crates below it. The compiler then rejects an import that points the wrong way.

- **One binary on top, `orx`.** It holds the CLI, the server shell and the desktop window.
- **Four product crates:** `chats`, `turns`, `runs`, `projects`.
- **Two plugin hosts:** `agents` and `compute`. Each coding agent and each backend lives behind one trait, and these crates never touch the store.
- **Four foundations:** `remote`, `account`, `store`, `system`.

The four existing frozen crates stay as they are.

The layer diagram draws only edges that no other path implies; each edge is a direct dependency.

![Layers](reorganization-layers.svg)

The grid shows every direct dependency, 42 in all, one row per crate. Rows run top to bottom in layer order, so a crate can only use crates to its right. Nothing ever sits on or left of the diagonal.

![Every dependency](reorganization-deps.svg)

### What was decided

| # | Question | Decision |
|---|---|---|
| 1 | Is the agent interface right? | Port Codex onto it in a spike before calling it final ([acceptance](#the-codex-spike)). |
| 2 | `chats` would be 30k+ lines | Split the turn loop (`turns`) from chat state (`chats`). `chats` uses `turns`, never the reverse. |
| 3 | Where openresearch.sh code lives | An `account` crate: every request to openresearch.sh, alphaXiv and the paper APIs goes through it. |
| 4 | Remote workspaces needed compute's SSH | A `remote` crate below `compute`: SSH, saved hosts, orx-host and the workspace gateway. |
| 5 | Hand-matched API types | One typed command table that generates the UI's TypeScript client, **done first**, so every later move is checked by the compiler on both sides. |
| 6 | How boundaries are enforced | Workspace crates. The compiler enforces the graph; no boundary script to maintain. |

## Why

| Problem | Measured on main |
|---|---|
| Two files hold the product | `commands/up.rs` 12.3k lines, `local/chat/mod.rs` 11.7k |
| No boundaries | 1,008 of 3,949 cross-module references break the graph above, across 123 files |
| Plugins reach into the product | Agent harnesses: 121 refs into the turn loop, 116 into the store. Backends: 66 into the engine, 59 into the store |
| The product reaches into plugins | 67 per-agent branches in chat code |
| Untyped API | 337 handlers; 278 return `Json<Value>`; 6 error-body shapes the UI tells apart by sniffing fields |
| Hand-kept client | `ui/src/api.ts` 3.6k lines, 223 hand-written types, 296 path literals; the CLI has about 63 more string paths |
| Hot files block everyone | 27 of the last 71 commits touch `up.rs` |

205 of the 1,008 bad references only reach helpers parked in the wrong place (`data_dir`, `now_ms`, settings in `telemetry.rs`, `atomic_write_with_mode`, `sh_quote`). Moving those helpers removes them.

## The crates

Sizes are today's lines mapped to each crate. "After" adds the handlers that move out of `up.rs` once the command table exists ([Commands](#commands)).

| Crate | Today | After | Owns |
|---|---|---|---|
| `orx` | 38.6k | ~25k | `main.rs` and the CLI verbs; the server shell (router, Host/Origin guard, server lifecycle, `ApiError`); the desktop window; applying updates and relaunching; publishing; the onboarding demo |
| `chats` | 8.1k | ~16k | Messages, history, attachments, the queue, swarm, delegation and subagents, forks and agent switches, run notices delivered into chats |
| `turns` | 12.5k | ~7k | The turn loop: reserve, launch, steer, permissions and gate tokens, checkpoints, compaction, interrupt, restart adoption and handoff |
| `runs` | 20.9k | ~23k | Commit snapshot and archive, the engine, monitor, watch, run logs and kept-log paging, run views and metrics, the CLI's run follow |
| `projects` | 10.0k | ~13k | Projects, Git, worktrees, files, skills, papers in a project, LaTeX and Overleaf, GitHub, remote workspaces |
| `agents` | 32.1k | ~33k | One folder per agent (Claude, Codex, OpenCode, ACP agents, Cursor and others), homes and isolation, detection, login, managed installs, prices |
| `compute` | 16.1k | ~17k | One folder per backend (local, ssh, slurm, k8s, ray, modal, tinker, Hugging Face, Vercel, openresearch rented GPUs), the backend contract, the 0.2.x SSH service |
| `remote` | 9.7k | ~11k | SSH transport and the auth breaker, `SshTarget`/`sh_quote`/`direct_run`, connection sharing, saved hosts, embedded `orx-host` and its install, the persistent remote `orx up`, the laptop gateway |
| `account` | 6.4k | ~10k | Credentials, the openresearch.sh client, alphaXiv sign-in and MCP relay, paper discovery (arXiv, OpenAlex, bioRxiv, PubMed, doi.org), telemetry, update check and download |
| `store` | 14.8k | ~14k | SQLite through Diesel, migrations, one module per noun |
| `system` | 6.5k | ~4k | Paths, `paced` timers, processes and kill trees, file locks, the keychain, shell env, the net client wrappers, settings (still one writer), the keeper client |

### Rules

- **Plugins never touch the store.**
  - `agents` and `compute` see only `system` and, for `compute`, `remote` and `account`.
  - `agents` gets what it needs from the store through `TurnInput` and gives it back through `TurnSink`.
  - `compute`'s `Handle`, `LaunchSpec` and `Contact` are versioned JSON that `runs` stores without looking inside.
- **One door to our servers.**
  - Anything that sends data to openresearch.sh or alphaXiv, including a user's search text sent to the paper APIs, goes through `account`.
  - Three other kinds of egress stay with their owners: cloud APIs in `compute`, GitHub and Overleaf in `projects`, and agent downloads in `agents`.
  - `account` carries data off the machine but never assembles what is published, so publishing lives in `orx`.
- **`store` knows rows, not product types.**
  - Product types that `store` names today move down into it as plain types, such as the host auth states.
  - If a type can't move down, the column holds JSON that the crate above decodes.
  - The startup import and legacy upgrade, which call engine, chat and Overleaf code, move up to `orx`.
- **Callbacks go through traits defined below.** When a lower crate must call up, it defines a trait and the crate above implements it:
  - `agents::TurnSink`, `agents::SessionEvents`
  - `turns::TurnObserver`
  - `compute::Fence`, `compute::HostAuth`

  The trait always sits with the crate that calls it.
- **No `orx-` prefix on new crates.** Directories are `crates/<name>`; package names avoid `orx-host*` and `openresearch-*`.

## Interfaces

### Agents ↔ turns

`agents::api` holds the trait, the static spec and the wire types that turns and the UI share. Those wire types, `WirePart`, `WirePrompt`, `SteerMessage`, `ContextUsage` and the rest, move out of `chat/mod.rs`, about 425 lines. `turns` implements `TurnSink`; agents never write the store or ack a keeper.

```rust
pub struct AgentSpec {                    // static data, no I/O
    pub id: Cow<'static, str>, pub name: Cow<'static, str>,
    pub caps: Caps,                       // chat, steering, resume, compaction, one-shot variants
    pub options: HarnessOptions,
    pub skills: SkillLayout,              // config home, roots, target, shim, session dir
}

#[async_trait]
pub trait Agent: Send + Sync {
    fn spec(&self) -> &AgentSpec;
    async fn detect(&self, snapshot: bool) -> Option<AgentInfo>;
    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult;
    async fn answer(&self, s: &SessionRef, p: &WirePrompt, a: &PromptAnswer) -> Result<ResumeAction>;
    async fn interrupt(&self, session: &str, steers: &[String]) -> InterruptOutcome;
    async fn end_session(&self, session: &str, why: EndReason);
    async fn adopt(&self, a: Adoption, ev: Arc<dyn SessionEvents>) -> Result<()>;
    async fn compact(&self, c: CompactInput, ev: Arc<dyn SessionEvents>) -> Result<CompactOutcome>;
    async fn one_shot(&self, r: OneShot<'_>, tools: bool) -> Result<OneShotReply>;
    // Claude-only extras have defaults: background tasks, continuations.
}

pub trait TurnSink: Send {                // synchronous, called in the turn's own task
    fn upsert(&mut self, p: WirePart, keep_children: bool);
    fn append(&mut self, part: &str, child: Option<&str>, delta: &str);
    fn checkpoint(&mut self, k: &KeptHandle, offset: u64, state: Value) -> Result<()>; // one transaction, then acks
    fn native_session(&mut self, id: &str, persist: bool) -> Result<()>;
    fn set_delivery(&mut self, d: DeliveryState, persist: bool) -> Result<()>;
    fn fail(&mut self, kind: &str, msg: String, setup: bool);
    fn retry(&mut self, r: RetryEvent) -> Option<(u32, Duration)>;
    fn usage(&mut self, u: UsageEvent);
    fn steer(&mut self, e: SteerEvent) -> bool;
    fn ask(&mut self, prompt: WirePart) -> PromptTicket;     // replaces the prompt_answered broadcast
    fn recovery_context(&self) -> Result<Option<String>>;
    // + parts, flush, title, resolve_stale_prompts, clear_plan_reset
}

pub trait SessionEvents: Send + Sync {    // what an agent starts outside a turn
    fn continuation(&self, s: &str);
    fn permission_mode(&self, s: &str, from: PermissionMode, to: PermissionMode);
    fn configuration(&self, s: &str, update: Value);
    fn unowned_usage(&self, s: &str, u: UsageEvent);
    // + title, background_changed, gate_restored
}
```

`TurnInput` carries everything an agent read from the store or the server today:
- the session, the native ids and the settings;
- the workspace: repo, playbook path, env, the orx MCP server, the gate token, the server port;
- a resume checkpoint, the prior parts, and a steering receiver;
- per-agent config, such as the OpenCode reviewer;
- a command classifier that `orx` provides. `plan_gate` uses it instead of parsing orx's own `Cli`.

Each agent's runtime (Claude, Codex, OpenCode, ACP) moves into its own folder, and `turns` holds `Arc<dyn Agent>`.

**Known misfits the interface absorbs:**
- **Claude:**
  - Permission prompts arrive through an HTTP bridge, which `turns` owns.
  - Claude starts continuation turns itself, reported through `SessionEvents::continuation`.
- **ACP:** agents are built per session from stored state, so the registry resolves `(id, Option<AcpLaunch>)`.
- **Codex:**
  - An interrupt returns raw items. `InterruptOutcome` carries them already reconciled.
  - Its reaper reports usage through `unowned_usage`.
- **Chat code:** its 67 per-agent branches become `spec().caps` checks or trait calls.

### Turns ↔ chats

`chats` calls `turns`:

```rust
reserve(session, why) -> TurnGuard;   launch(turn_row, guard) -> TurnSubmission;
steer(session, SteerMessage) -> Outcome;   interrupt(session, StopMode) -> StopReport;
answer(PromptAnswer) -> ResumeAction;   compact(session, kind);
is_busy / busy_sessions / waiting_on;
adopt_kept_work / resume_turns / hand_off / stop_for_shutdown / keep_leases;   // restart
```

`turns` calls back through `TurnObserver`, which `chats` registers at startup. It carries `turn_ended(session, outcome) -> NextHolder`, which drains the queue, starts a continuation or applies a usage hold, plus `session_changed` and `continuation`. That replaces the direct `drain_queue` and `finish_turn` calls inside the turn loop today.

**The cut through `chat/mod.rs`:**

| `turns` (~5.75k of mod.rs, plus `adoption.rs`, `handoff.rs`) | `chats` (~5.8k of mod.rs, plus siblings) |
|---|---|
| `TurnCtx`, checkpoint and flush | Wire JSON, attachments, import |
| Launch, finish, interrupt, `stop_turn` | Queue, `drain_queue`, `send_message*` |
| Tool-target reconciliation | `recover_turn`, fork and branch, agent switch |
| Compaction | Session settings, delete |
| Permissions and gate tokens, steering | Run notices (`engine/notify.rs` moves here) |
| `TurnGuard`, slot, leases, restart, `hand_off` | Delegation, `env_request`, news, `project_move`, subagent, `usage_hold`, swarm |

The process-kill and env helpers (about 560 lines) go to `system`.

### Runs ↔ compute

The backend contract moves from `engine/mod.rs` into `compute::api`. That covers `Backend`, `Fence`, `Handle`, `WatchedRun`, `LaunchError`, `Observation`, `Recovery`, `RunIntent`, `CancelOutcome` and the log paging types. `LaunchSpec`, `Contact` and `Quote` move from the store into compute.

A `RunSpec` owned by `compute` replaces the clap `ExpRunArgs` that backends read today. Run-log keeping moves from `up/api_v2.rs` to `runs`.

```rust
trait Backend {
  fn spec(&self) -> &'static BackendSpec;          // id, label, aliases, settings fields, billing, logo
  async fn check(&self, s: &Settings) -> Check;
  async fn quote(&self, spec: &LaunchSpec) -> Result<Option<Quote>>;
  async fn prepare(&self, run: &RunSpec, src: &SourceSnapshot, id: &RunId) -> Result<LaunchSpec>;
  async fn launch(&self, spec: &LaunchSpec, fence: &dyn Fence) -> Result<Handle, LaunchError>;
  async fn recover(&self, spec: &LaunchSpec, cancelled: &dyn Fn() -> bool) -> Recovery;
  async fn observe(&self, runs: &[Watched], budget: Duration) -> Vec<(RunId, Observation)>;
  async fn read_log(&self, run: &Watched, f: LogFile, r: ByteRange) -> Result<LogPage>;
  async fn signals(&self, run: &Watched, prev: Option<&Snapshot>) -> Result<Option<Snapshot>>;
  async fn cancel(&self, run: &Watched) -> CancelOutcome;
  async fn cleanup(&self, run: &Watched) -> CancelOutcome;
}
```

Which backends fit:
- **As-is:** local, tinker and the API backends.
- **After `HostAuth`:** ssh and slurm.
- **Needs a rewrite of about 1k lines:** the openresearch rented-GPU adapter, whose one `observe` drives provisioning, lease, bootstrap and teardown.

`runs` uses `agents` directly for one thing: one-shot model calls for watch digests. That is a downward edge, so no injection is needed.

### Commands

Every route becomes a type, and one registry drives the HTTP routes, the MCP tools, `orx schema` and the generated TypeScript client.

```rust
pub trait Command: 'static {
    const NAME: &'static str;              // "runs.cancel": TS function name and MCP tool name
    const METHOD: Method;                  // Method::None for MCP-only tools
    const PATH: &'static str;              // never edited once shipped
    const AGENT: Agent = Agent::No;        // No | Tool { roles } | Cli
    type Path: DeserializeOwned + JsonSchema;
    type Input: DeserializeOwned + JsonSchema;
    type Output: Serialize + JsonSchema;
    type Error: ErrorBody = ApiError;      // ApiError still writes {"error": msg} byte for byte
    type Service;                          // the crate's own handle; orx provides it
    fn handle(svc: &Self::Service, cx: &Caller, path: Self::Path, input: Self::Input)
        -> impl Future<Output = Result<Self::Output, Self::Error>> + Send;
}
```

- **Where the trait lives.** The trait and the registry macro live in `system::api`, so each product crate defines its own commands next to its logic. `orx` mounts each crate's registry, and `up.rs` shrinks to the shell, about 3.5k lines.
  - **Not decided yet:** Before this phase the trait sits in `up/command.rs` with a single `Cx`. `Service` comes in when commands move into crates.
- **Schemas.** schemars 1.2 is already in `Cargo.lock`, so making it a direct dependency adds no crate. A dependency-free `ui/scripts/api-gen.mjs` of about 120 lines reads `orx schema` output and writes `ui/src/api.gen.ts`: per-command types plus a `{method, path}` map behind one `call(name, path, input)`.
  - Rejected: `json-schema-to-typescript`, about 40 npm packages, and still needs our own route map.
  - Rejected: `ts-rs`/`specta`, a second derive, and MCP still needs JSON Schema.
- **Errors.** The five other error shapes become one flattened `ErrorDetail` union, so the UI stops sniffing fields.
- **Events.** One `UiEvent` enum (`#[serde(tag = "event", content = "data")]`) replaces `emit(&str, Value)` at 108 call sites and 21 event names. The SSE bytes stay the same. `/api/run-events` gets its own `RunStreamEvent`.
- **The CLI.** The CLI's client of `orx up` is `plane/local_plane.rs`, not `client.rs`. It gains `invoke::<C>()`, and its about 63 string paths and local decode structs go away. CLI and server are version-locked, so sharing Rust types is safe.
- **MCP.** `tools/list` filters the registry by `AGENT`. `tools/call` deserializes into `C::Input`. This replaces 35 hand-written schemas and a string `match`. Per-role schemas become separate input types.
- **Raw routes stay raw:** WebSockets, files, media, SSE and `/_orx/*`. Only their paths and query parameters get typed.

## Contracts that must not break

Old builds keep running after an update: open dashboard tabs, desktop windows, agents' `orx mcp`, keepers from the last server, files on disk. The reorganization can move the code that reads and writes the things below anywhere, but never changes their bytes. Everything else (module paths, type and function names) is free to change. The store is the one exception: only the server opens it, so a numbered migration may reshape it, but the reorganization itself needs none.

| Contract | Who still reads it |
|---|---|
| Host disk layout, `::orx::` records, host protocol v5 | Running wrappers from every build |
| Keeper `owner.json`, per-agent keeper `state`, `orx keep DIR` before any thread starts | Live keepers; the next server adopts them |
| Turn checkpoint shape `{"ctx": CtxCheckpoint, "harness": …}` | Turns resumed after an upgrade |
| `/api/v2/hello`, `/api/v2/*`, the 409 version refusal, `/_orx/*`, `/api/health`, `/api/internal/mcp`, `/api/internal/permissions`, `/api/app-window*`, `/api/pending-work` | Older CLIs, long-lived agents' `orx mcp`, desktop shells, remote gateways |
| Every JSON shape the dashboard reads (fields may be added, never removed, renamed or made required) | Open dashboard pages keep their old JS across a server restart |
| Existing `migrations/` names under `embed_migrations!` (new migrations may reshape tables) | Every existing `store.db` records which ran |
| `settings.json` (one writer), `credentials.json`, `run-logs/`, `.orx` share files | Every installed version |
| Telemetry payloads, update manifests, `APP_NAME = "openresearch-cli"` (receipt path, installer names, User-Agent) | openresearch.sh, the release workflows, installed copies |
| Agent-facing CLI verbs and hidden commands (`mcp`, `remote-host`, `plan-gate`, …) | Live agent sessions with loaded skills; rename only with an alias |

**Guards:**
- Frozen routes register with `frozen: true`. `orx schema --check-frozen` compares them against a committed snapshot.
- The generator fails if an output field that exists on `main` is removed or newly required.
- Every crate takes `version.workspace = true`. `CARGO_PKG_VERSION` feeds the version handshake at 24 sites, and drift would break it.

## Migration

Moves and behaviour changes never share a PR.

```mermaid
flowchart LR
  A["1 · Typed commands<br/>one PR"] --> C["3 · Interfaces in place<br/>types down, sink traits"]
  B["2 · Codex spike<br/>locks the agent API"] --> C
  C --> D["4 · Extract crates bottom-up<br/>system → … → chats"]
  D --> E["5 · Commands move<br/>into their crates"]
```

### 1. Typed commands (first, one PR)

All of it lands in one PR, so `main` never has two ways to define a route. Inside the PR, commits run in this order, each one building and passing clippy:

| Commit | What | Size |
|---|---|---|
| 1 | `Command`, the registry macro, `orx schema`, `api-gen.mjs`, both generated files, the CI check | ~600 |
| 2 | `ErrorBody` + `ErrorDetail`; `api.ts` reads the union | ~250 |
| 3 | `UiEvent`, 108 emit sites, typed `events.ts` | ~700, mechanical |
| 4–9 | All 337 handlers, one area per commit: settings and compute, projects and files, chat, runs (`api_v2`), agents and OpenCode, swarm, usage and update | 0.8–1.5k each |
| 10 | MCP tools onto the registry | ~900 |
| 11 | CLI `invoke::<C>` at about 63 sites | ~500 |
| 12 | Delete `ApiResult`/`OpenCodeResult` and the hand-written `api.ts` types. Command names replace the URL matching in `invalidation.ts`. Lint `"/api/` literals out of `ui/src`, except in `api.gen.ts` | ~300 |

About 10–12k changed lines in total.

- **Same bytes.** Every converted command must serialize to the same keys as today's `json!`. Watch for `null` versus a missing key, `#[serde(flatten)]` in `ApiRun`, and the untyped `backend: Value`. The PR carries a script that records every route's response on `main` and on the branch, and shows the diff, because e2e only runs in the merge queue.
- **Landing it.** `up.rs` and `api.ts` change in about 8 PRs a day, so the branch rebases daily, preferably with a short freeze on those two files announced a day ahead. Conflicts in the generated files are resolved by regenerating, never by hand; they are sorted by command name and marked `linguist-generated`.
- **Review.** Reviewers read it commit by commit. The `curl` diff is the evidence that behaviour didn't change.

### 2. The Codex spike

Port Codex onto `agents::api` on a branch, before step 3 calls the interface final. It is about 2–3k changed lines:
- `harness/codex.rs`, 4k lines, with about 161 `ctx.` call sites and 14 store calls;
- `impl TurnSink for TurnCtx`;
- a fake Codex app-server for e2e. It is needed because `e2e/src/fake-agent.ts` only speaks ACP, so no Codex journey exists today.

It passes when:

1. The Codex code builds with no dependency on the store, chats or commands. `Cargo.toml` enforces this, not convention.
2. A normal turn streams the same text, reasoning, tool and plan cards, usage and native thread id as `main`.
3. Killing `orx up` after `turn/start` is accepted and restarting resumes from the keeper offset: no duplicate or missing parts, no double-counted usage.
4. Killing it between `preparing_turn` and `turn/start` either resumes or fails with `NotSent` ("Retry the message").
5. A steer mid-turn is delivered exactly once. A steer racing the turn's end, or sent after `parent_done`, goes back to the queue.
6. Answering a permission card works during the turn and after a restart on the adopted client. After the turn ends, it resolves the stale card instead of erroring.
7. An interrupt returns reconciled items and settles the steers.
8. A crash after the database commit but before `keeper.ack` replays without duplicates. A failed write never acks.
9. Native compaction, fallback compaction and a one-shot title all work.
10. The `restart.spec.ts` journeys pass against the fake Codex.

If any check fails, the interface changes before step 3, not during the migration.

### 3. Interfaces in place

These PRs change no file locations. They break the back-edges so that each crate can later be extracted.

- Move the leaf helpers to their `system` homes, which clears 205 references. Settings move out of `telemetry.rs` here; 17 files use them.
- Move the wire types into `agents::api`, the backend contract into `compute::api`, and the SSH plumbing (`SshTarget`, `sh_quote`, `direct_run`, ControlMaster helpers) toward `remote`.
- Introduce `TurnSink`, `SessionEvents` and `TurnObserver` (the behaviour change). The 21 agent `Store::open` calls and the 14 `ChatHost` uses go through them.
- Replace store wake calls with a callback or channel. Move the startup import and the legacy upgrade up.

### 4. Extract crates, bottom-up

A crate can be extracted once nothing in it imports from what remains, and from then on the compiler holds the line. Order: `system → store → account → remote → compute → agents → projects → runs → turns → chats`; `orx` is what is left.

| Step | Lines | What blocks it today |
|---|---|---|
| `system` | ~4k | `config.rs` mixes concerns, so it splits five ways: credentials to account, Overleaf credentials to projects, synced env to runs, SSH to remote, paths and `paced` stay. `shell_env` comes down. `keep.rs`'s handoff goes to `orx`, its keeper client to `system`. |
| `store` | 14.5k | 47 upward references: host auth types, `BackendDescriptor`, `Phase`, handles, artifacts, chat attachments, overleaf, telemetry, import, legacy upgrade |
| `account` | 10.6k | Settings; `telemetry/harness.rs` goes up to agents; `publish_project` takes a bundle, not `share::Manifest`; update relaunch goes to `orx` |
| `remote` | ~11k | `jobs/ssh` imports `LegacyTransport`, `Handle` and `remote_host`; `up_remote.rs` uses `commands::up` |
| `compute` | ~14k | `compute.rs` imports eight `local::*` modules; engine and adapters import each other |
| `agents` | ~34k | Harnesses import the turn loop (done in step 3), and `plan_gate` parses `Cli` |
| `projects` | ~14k | The demo calls back from projects and turns. It becomes a `TurnInput` decorator that `orx` registers. |
| `runs` | ~19k | About 40 imports of `api_v2::{kept_log, notices_queued, kept_ranges, Filter, cancel_run…}`; `plane.rs` reads run rows |
| `turns`, `chats` | ~20k | The `chat/mod.rs` cut above. `in_local_session`, `trusted_up_port` and `UP_VERSION_ENV` move to `system` |

**Per-crate mechanics:**
- **Workspace setup:**
  - Add the crate to `members` and `default-members`.
  - Set `[lints] workspace = true` and `[package.metadata.dist] dist = false`.
  - Keep shared dependency features in `[workspace.dependencies]`.
- **Test containment:**
  - `config.rs` keeps tests out of the real home with 15 `#[cfg(test)]` sites. Those stop working across crates.
  - `system` therefore gets a `test-hooks` feature that dev-dependencies enable. This is the hidden blocker in step one.
- **`build.rs` splits:**
  - `ORX_BUILD_CHANNEL` goes to `account`.
  - The `desktop_app` cfg goes to each crate that uses it, behind a forwarded `desktop` feature.
  - `host_binaries.rs` goes to `remote`, `agent_skills.rs` to `agents`, and the Windows icon stays in `orx`.
- **Paths:**
  - `embed_migrations!` and `RustEmbed` resolve from `CARGO_MANIFEST_DIR`. `include_str!` resolves from the file (`SKILL.md`, the playbook, `helper.py`, `ui/messages/en.json`, `ui/dist`).
  - Each extraction updates them, `diesel.toml`, and the CI path filters.
- **Workflows:**
  - `telemetry-contract.yml` changes to `-p account`, along with the test path it greps.
  - The digest test in `release-checks.yml` moves with `remote`.
  - Release builds keep `--bin orx` on the root package.
  - The `disallowed-methods` reasons in `clippy.toml` name new paths.

Each extraction PR is a move only. It is verified by fmt, clippy on all three platforms and with `--features desktop`, the merge-queue e2e run, and a release-build smoke test for embedded paths.

**Build time:** `orx`, at about 25k lines, and `agents`, at about 34k, stay the serial critical path. The gain is incremental: editing `chats` or `agents` no longer recompiles `store`, `account` or `remote`.

### 5. Commands move into their crates

With crates in place, each area's handlers move from `up.rs` into the crate that owns the noun, behind `Service`. The two hot files then disappear: `up.rs` becomes the shell, and `chat/mod.rs` has already split across `turns` and `chats`. Land these on low-traffic days, announced a day ahead, with a codemod authors can rerun on their branches.

## Failure paths

- **orx restarts mid-migration.** No step changes a stored byte or needs a migration, so a server built from any commit adopts the previous one's keepers, turns and runs.
- **Older peers.**
  - The CLI and remote workspaces are version-locked and refuse with 409.
  - The paths that bypass the lock are frozen and snapshot-checked: long-lived `orx mcp`, desktop shells, `/_orx/*`, and open dashboard pages.
  - `orx-host` speaks `orx-host-proto` over SSH, not this API, so it is unaffected.
- **Conflicts with in-flight work.** The typed-commands PR rebases daily behind a short freeze on `up.rs` and `api.ts`. Later, hot files move last. The generated client is regenerated, never merged by hand.
- **A wrong interface.** The Codex spike runs before step 3. Step 3 lands in place, so it can be reverted without undoing any moves.

## Open items

These don't block step 1.

- **For a yes before the typed-commands PR:**
  - the exact `Command` shape;
  - the JSON format of `orx schema`;
  - checking in `api.schema.json` and `api.gen.ts`;
  - a debug build in the Rust CI job to diff the schema. Its cost is unmeasured.
- **Small homes still to settle:**
  - `workspace_state.rs`: UI state that the store persists. The store keeps a key/value table, and the type moves to `orx`.
  - Per-agent usage (`agents`) versus run spend (`runs`); the combined usage views live in `orx`.
  - The public-IP lookup to ipaddress.to in `commands/up/network.rs` needs checking against the storage essay's egress list.
- **Out of scope:** the `openresearch-cli` package name. It is shipped in the installer, the receipt path and the User-Agent, so renaming it needs its own transition plan.
