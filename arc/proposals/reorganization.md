# Reorganizing orx into independent modules

Status: proposal. Based on `origin/main` @ 0f6ac920 (2026-12-14). Every number here was measured on main; the seven commits since the review (@86d3f4fc) touched 152 lines and change none of them.

## The answer

Split the one 176k-line crate into **six modules with one-way dependencies**. Two of them are plugin hosts (agents, compute) that core drives through traits, and one is a thin layer of frozen wire contracts that every process shares. Clients (CLI, desktop, dashboard) only call core's API.

```mermaid
flowchart TB
  subgraph L1["1 · Clients"]
    direction LR
    cli
    desktop
    dashboard["dashboard (ui/)"]
  end
  subgraph L2["2 · Product"]
    core
  end
  subgraph L3["3 · Plugins"]
    direction LR
    agents
    compute
  end
  subgraph L4["4 · Machines"]
    remote
  end
  subgraph L5["5 · Foundations"]
    direction LR
    system
    wire
    crates["frozen crates<br/>host · host-proto · keep · signals"]
  end

  L1 --> core
  core --> agents & compute & remote
  compute --> remote
  agents & compute & remote --> system
  remote --> crates
  L1 & core & remote --> wire
```

Each layer depends only on layers below it. Read top to bottom: clients call core; core drives the plugins and remote machines; everything rests on the foundations. The callbacks run upward without breaking this: agents and compute define `TurnSink` and `RunSink`/`HostAuth`/`Fence`, and core implements them, so nothing below core ever names a core type.

## Why: what's wrong today

| Problem | Measured |
|---|---|
| Two files hold the product | `commands/up.rs` 12.3k lines (236 routes, untyped `Json<Value>`), `local/chat/mod.rs` 11.7k |
| No real boundaries | 757 imports point the wrong way against this cut: agents→core 322, compute→core 191, core→cli 94, system→core 77 |
| Plugin interfaces live inside core | `ChatHost`/`TurnCtx` in `chat/mod.rs`, `Backend`/`Handle` in `engine/mod.rs`, `LaunchSpec`/`Contact` in the store |
| Plugins reach into the database | `Store::open` 446 times, 41 of them in agent code |
| Agent and backend logic leaks out | ~170 agent-name branches and 222 backend-kind branches outside their homes in Rust, ~270 more in the UI |
| Three compute traits for one idea | `ComputeBackend`, `engine::Backend`, `api::Api`, plus a flat 20-field `BackendDescriptor` |
| Hand-kept client | `ui/src/api.ts` 3.6k lines, 223 hand-written types, 275 path literals |
| Hot files block everyone | 60-day PR touches: `up.rs` 152, `ChatPanel.tsx` 122, `api.ts` 116, `chat/mod.rs` 99 (~8.5 PRs/day) |

Recent main made this cheaper: #1285 (only `orx up` opens the store, CLI is a same-version client), #1305 (Diesel, store split per noun), and #1303 (remotes pinned to the laptop's build) mean the versioned `/api` is **no longer a shipped contract**, so it can be regenerated freely.

## The modules

### core (~96k lines; `runs` splits out early)
The product: projects, chats, swarm, runs, monitoring and watch, writing (LaTeX/Overleaf), usage, the HTTP server, and the store.
- **Owns the database.** The connection type is unnameable outside `core`. Each noun keeps its own tables and queries (already true in `src/store/*.rs`).
- **Interface:** one API, commands in and one event stream out (see [Core's API](#cores-api)).
- **`integrations/`:** one file per outside service (openresearch.sh, alphaXiv, GitHub, Overleaf, literature APIs).
- **First internal cut:** `runs` (engine, monitor, watch, run views; ~15–20k) becomes its own module beside `chats`, with the server a thin shell over both.

### agents (~33k)
Each coding agent behind one trait. Today's Harness has 27 methods; 12 only return data and become an `AgentSpec`.
```rust
trait Agent {
  fn spec(&self) -> &AgentSpec;            // ids, binaries, login/update, auth domains, caps, skill layout, pool kind
  async fn detect(&self, snapshot: bool) -> Option<AgentInfo>;
  async fn prepare_home(&self, p: &Profile) -> Result<Home>;
  async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult;
  async fn compact(&self, s: &NativeSession, sink: &mut dyn TurnSink) -> Result<CompactOutcome>;
  async fn one_shot(&self, r: OneShot<'_>) -> Result<OneShotReply>;
  async fn adopt(&self, native_id: &str, cwd: &Path) -> Result<Adoption>;
}
trait TurnSink { // core implements; writes are acknowledged, so checkpoints stay atomic
  fn part(..); fn delivery(..); fn usage(..); fn native_session(..); fn config(..);
  async fn next_steer(..) -> Option<Steer>; async fn permission(..) -> Answer;
}
```
- **Rule:** agents never depend on core. They call back only through `TurnSink`; `TurnInput` carries the session, history and delegation so agents never query the store.
- One folder per agent. Capabilities are data, so the ~170 name checks become `spec().caps.*`.

### compute (~28k)
Each backend behind one trait.
```rust
trait Backend {
  fn spec(&self) -> &'static BackendSpec;   // id, label, aliases, settings fields, flags, billing, logo
  async fn check(&self, s: &Settings) -> Check;
  async fn quote(&self, spec: &LaunchSpec) -> Result<Option<Quote>>;
  async fn prepare(&self, args: &RunArgs, src: &SourceSnapshot, run: &RunId) -> Result<LaunchSpec>;
  async fn launch(&self, spec: &LaunchSpec, fence: &dyn Fence) -> Result<Handle, LaunchError>;
  async fn recover(&self, spec: &LaunchSpec, cancelled: &dyn Fn() -> bool) -> Recovery;
  async fn observe(&self, runs: &[Watched], budget: Duration) -> Vec<(RunId, Observation)>; // batched
  async fn read_log(&self, run: &Watched, f: LogFile, r: ByteRange) -> Result<LogPage>;
  async fn signals(&self, run: &Watched, prev: Option<&Snapshot>) -> Result<Option<Snapshot>>;
  async fn cancel(&self, run: &Watched) -> CancelOutcome;
  async fn cleanup(&self, run: &Watched) -> CancelOutcome;
  fn locate(&self, run: &Watched) -> Option<RunLocation>;
}
```
- **Rule:** compute never depends on core. `Handle` is opaque versioned JSON that core persists; `Fence` and `HostAuth` are traits core implements.
- One folder per backend, replacing today's spread over `jobs/`, `engine/adapters/`, `local/<backend>.rs` and `compute.rs`. Run-log keeping moves here from `up/api_v2.rs`.
- Fits as-is: local, tinker, the five API backends. Fit after `HostAuth`: ssh, slurm. **Needs a rewrite (~1k lines):** the openresearch rented-GPU adapter, whose single `observe` drives provisioning, lease, bootstrap and teardown.
- The 0.2.x SSH service is a frozen legacy module behind `read_log`/`cancel` only.

### remote (~8k plus the host crates)
Everything about another machine: the SSH transport and its auth breaker, saved hosts, `orx-host` install and update, the persistent remote `orx up`, and the laptop gateway (`up_remote.rs`, `remote_host.rs`, `plane/`). Today this code sits under `commands/` and is treated as client code, but it is server code shared by compute (ssh/slurm) and core (remote workspaces).

### system (~9k)
Leaf utilities only: paths, processes (including `kill_agent_tree`), file locks, keychain, the net client, update fetch and verify, and **settings** (moved whole out of `telemetry.rs`, still the single writer). `config.rs` splits between system and core. Update *restart and handoff* move to the server and desktop.

### wire (small)
One home for every contract that another build of orx still meets: server and host descriptors, header names (`x-orx-version`, `x-orx-build`, `x-orx-chat`, `x-orx-cwd`), `ORX_*` env names, control ops, MCP tool names and schemas, and the unversioned routes. The `orx-host-proto`, `orx-keep`, `orx-host` and `orx-signals` crates stay separate, each beside its `FROZEN.md`.

### Clients and the rest

| | Holds |
|---|---|
| `cli` | `main.rs` and the `orx` commands; each calls `client.call::<Command>()` |
| `desktop` | the window, the `--app-window` child, server lifecycle (`app/FROZEN.md` moves with it) |
| `dashboard` (`ui/`) | uses only the generated client; `components/<feature>/`, primitives in `components/ui/` |
| `content/` | `SKILL.md`, `SYSTEM_PROMPT.md`, `agent-skills/`, `agent-playbook/`, `demo/` |
| `release/` | `macos/`, `linux/`, `windows/` |
| `e2e/` | journeys, grouped by noun |

## Core's API

One file per command, grouped by noun, and one registry that drives three things.

```mermaid
flowchart LR
  cmd["core/api/runs/cancel.rs<br/>impl Command"] --> reg[registry]
  reg --> http[axum routes]
  reg --> mcp[MCP tools/list + call]
  reg --> schema["orx schema"] --> gen["ui/src/api.gen.ts"]
```

```rust
#[derive(Deserialize, JsonSchema)] struct Cancel { id: RunId }
impl Command for Cancel {
  const NAME: &str = "runs.cancel";          // also the MCP tool name
  const ROUTE: (Method, &str) = (POST, "/api/runs/{id}/cancel");
  const AGENT: Access = Access::None;
  type Output = Cancelled;
  async fn run(self, cx: &Cx) -> Result<Cancelled, ApiError>;
}
```
- **Schemas:** schemars 1.x (already in `Cargo.lock`). A ~100-line `ui/scripts/gen-api.mjs` writes a checked-in `api.gen.ts`, which replaces the 223 hand-written types. `node dev.ts` regenerates it; the merge queue checks it's current.
- **CLI and agents:** the CLI shares the Rust types directly (same binary). The MCP endpoint lists commands the caller's `AGENT` access allows, replacing 31 string-matched tool arms and 34 hand-written schemas.
- **Events:** one typed `Event` enum and one stream replace `/api/events` (three producers, one a 500 ms store poll) and `/api/run-events`. Events carry ids, versions and offsets, never large payloads. Writes publish events directly instead of being polled. WebSockets stay only for terminal and SSH bytes.
- **Delete on the way:** 11 dead routes, and 7 routes duplicated between `up.rs` and `up_remote.rs`.

## Contracts that must not break

The reorg moves these to a single home but never changes their bytes.

| Contract | Why it's frozen |
|---|---|
| Host disk layout, `::orx::` records, protocol v5 | wrappers from every build are still running |
| Keeper: `owner.json`, `orx keep DIR` before any thread starts | live keepers and later servers adopt them |
| Desktop window contract (`app/FROZEN.md`), `server.json` | older windows talk to newer servers |
| Unversioned routes: health, v2/hello, internal/mcp, internal/permissions, ssh-service, headless/stop-if-idle, app-window, pending-work, update | callers that send no version header |
| `migrations/` folder names under `embed_migrations!`, the `orx.db` import | recorded in every existing `store.db` |
| Stored JSON enums (`Handle`, `Contact`, `LaunchSpec`, notices) | persisted rows |
| `settings.json` (one writer), `credentials.json`, `run-logs/`, `.orx` share files | read by every installed version |
| Telemetry payloads, update manifests | openresearch.sh and release workflows |
| Agent-facing CLI verbs and hidden commands (`mcp`, `remote-host`, `plan-gate`, …) | live agent sessions keep their loaded skills; rename only with an alias |

## Migration

Moves and behaviour changes never share a PR. Cold code moves first, and hot files are split last.

```mermaid
flowchart LR
  A["1 · Boundary ratchet<br/>check script + blame-ignore"] --> B["2 · Break back-edges in place<br/>move interface types"]
  B --> C["3 · Sink traits<br/>store private to core"]
  C --> D["4 · Cold moves<br/>system → compute → agents → remote"]
  D --> E["5 · content/ · release/"]
  E --> F["6 · Rename into core / cli / desktop"]
  F --> G["7 · Split up.rs, then chat/mod.rs<br/>weekends, codemod in PR"]
  G --> H["8 · Generated TS client"]
  H --> I["9 · Workspace crates<br/>once ratchet = 0"]
```

1. **Ratchet first (S).** `scripts/check-boundaries.mjs` maps each file to its module and fails if any wrong-way edge count rises above the checked-in baseline. Counts can only go down, so nothing gets worse while the rest lands.
2. **Break back-edges without moving files (4–6 PRs).** Move `ChatHost`/`TurnCtx`, `Backend`/`Handle`/`LaunchSpec` and the shared utilities (`data_dir`, `now_ms`, `atomic_write`, the settings accessors) to where their callers point down to them. This removes about 380 of the 757 edges.
3. **Sink traits (M, behaviour change).** `TurnSink`, `RunSink`/`HostAuth`/`Fence`, and the 41 agent `Store::open` calls go through them.
4. **Cold moves.** In order: system, compute (by backend family), agents, remote. Low churn, so few conflicts.
5. **`content/` and `release/`.** Touches `build.rs`, about 30 `include_str!` paths, the CI path filters and the release workflows.
6. **Rename** the remaining paths into core, cli and desktop.
7. **Split the hot files**, one per PR, on weekends, announced a day ahead, with a codemod authors can re-run on their branches.
8. **Generate the client** and delete the hand-written `api.ts` types in the same PR.
9. **Workspace crates last.** Only possible once the ratchet is zero (cycles can't cross crates). Measure `cargo build --timings` first: the payoff is that edits to core stop recompiling agents and compute (~60k lines).

Every move PR is verified by fmt, clippy on all three platforms, the merge-queue e2e run, and a release-build smoke test for embedded paths.

## Open decisions

These are the expensive ones, so the team should say yes or no before step 2.

1. **The sink traits.** Making agents and compute talk to core only through `TurnSink` and `RunSink` is the one real redesign here, not a file move. It touches turn checkpoints and restart adoption.
2. **`remote` as its own module** rather than folding it into core or compute.
3. **Generated client and one event stream.** This adds schemars derives to about 196 handlers and one devDependency (`json-schema-to-typescript`).
4. **Splitting `runs` out of core now or later.** Without it, core stays near 96k lines.
5. **The ratchet baseline.** It allows today's violations to exist while counting them down, so the team should agree it isn't a silenced rule.
6. **The openresearch rented-GPU rewrite** (~1k lines), needed for it to fit the compute trait.
7. **Workspace crates at the end, or never.** Only worth it if `--timings` shows the compile-time win.
