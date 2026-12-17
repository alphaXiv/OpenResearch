# Reorganizing orx into layered crates

Status: implemented in one PR. Decisions agreed 2026-12-14, measured on `main` @ 0f6ac920. [What shipped](#what-shipped) records where the result differs from the plan.

## The plan

Split the 176k-line crate into eleven workspace crates, in one PR. Each crate may use only the crates below it, and the compiler enforces that.

- **`orx`**, the binary: CLI, server shell, desktop window.
- **Product:** `chats`, `turns`, `runs`, `projects`.
- **Plugins:** `agents`, `compute`. One trait each; they never touch the store.
- **Foundations:** `remote`, `account`, `store`, `system`, plus the existing frozen crates.

The layer diagram draws only the edges that no other path already implies:

![Layers](reorganization-layers.svg)

The grid shows all 42 direct dependencies. A crate only ever uses crates to its right:

![Every dependency](reorganization-deps.svg)

| Decision | Choice |
|---|---|
| Agent interface | Port Codex onto it first; the other agents follow once it passes |
| `chats` would be 30k+ lines | Split the turn loop (`turns`) from chat state (`chats`) |
| openresearch.sh code | An `account` crate, the one door to our servers |
| SSH for remote workspaces | A `remote` crate below `compute` |
| Hand-matched API types | A typed command table that generates the TS client, the first step |
| Enforcement | Workspace crates, not a lint script |

## Why

- **Two files hold the product:** `up.rs` (12.3k lines) and `chat/mod.rs` (11.7k). 27 of the last 71 commits touched `up.rs`.
- **No boundaries:** 1,008 of 3,949 cross-module references break the graph above. 205 of them only reach misplaced helpers.
- **Plugins and product are tangled:**
  - Agent code reaches into the turn loop (121 references) and the store (116).
  - Backend code reaches into the engine (66) and the store (59).
  - Chat code has 67 branches that check for a specific agent.
- **Untyped API:** 278 of 337 handlers return `Json<Value>`. The `api.ts` client is hand-kept (223 types, 296 path literals), and the CLI has about 63 more string paths.

## The crates

| Crate | Lines after | Owns |
|---|---|---|
| `orx` | ~25k | CLI verbs, server shell (router, Host/Origin guard, lifecycle), window, update relaunch, publishing, onboarding demo |
| `chats` | ~16k | Messages, queue, attachments, swarm, delegation, forks, run notices |
| `turns` | ~7k | Turn loop: launch, steer, permissions, checkpoints, compaction, interrupt, restart adoption |
| `runs` | ~23k | Snapshots, engine, monitor, watch, run logs, run views |
| `projects` | ~13k | Projects, Git, worktrees, files, skills, LaTeX/Overleaf, GitHub, remote workspaces |
| `agents` | ~33k | One folder per agent; homes, detection, login, installs |
| `compute` | ~17k | One folder per backend; the backend contract; the 0.2.x SSH service |
| `remote` | ~11k | SSH transport and auth breaker, saved hosts, `orx-host` install, remote `orx up`, gateway |
| `account` | ~10k | Credentials, openresearch.sh and alphaXiv clients, paper search, telemetry, update download |
| `store` | ~14k | SQLite via Diesel, migrations, one module per noun |
| `system` | ~4k | Paths, timers, processes, locks, keychain, shell env, settings, keeper client |

**Rules**

- **Plugins never touch the store.** Agents get their data in `TurnInput` and send changes back through `TurnSink`.
- **`account` is the only path to openresearch.sh and alphaXiv.** That includes a user's search text sent to paper APIs. Calls to cloud providers stay in `compute`, GitHub and Overleaf in `projects`, and agent downloads in `agents`.
- **Callbacks use traits defined in the lower crate.** The crate above implements them: `agents::TurnSink`/`SessionEvents`, `turns::TurnObserver`, `compute::Fence`/`HostAuth`.
- **`store` never names a product type.** It owns tables, transactions and migrations. Typed JSON columns go through a generic accessor (`get_json::<T>` / `set_json`), and each type lives with the crate that owns it. Examples: compute's `Handle`, the dashboard's `WorkspaceState`. The startup import and the legacy upgrade move up to `orx`.

## Interfaces

**Agents ↔ turns.** The trait and the shared wire types (`WirePart`, `WirePrompt`, …) live in `agents::api`. `turns` implements `TurnSink`. Agents never write the store or acknowledge a keeper.

```rust
pub trait Agent: Send + Sync {
    fn spec(&self) -> &AgentSpec;   // static: id, caps, options, skill layout
    async fn detect(&self, snapshot: bool) -> Option<AgentInfo>;
    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult;
    async fn answer(&self, s: &SessionRef, p: &WirePrompt, a: &PromptAnswer) -> Result<ResumeAction>;
    async fn interrupt(&self, session: &str, steers: &[String]) -> InterruptOutcome;
    async fn adopt(&self, a: Adoption, ev: Arc<dyn SessionEvents>) -> Result<()>;
    async fn compact(&self, c: CompactInput, ev: Arc<dyn SessionEvents>) -> Result<CompactOutcome>;
    async fn one_shot(&self, r: OneShot<'_>, tools: bool) -> Result<OneShotReply>;
    async fn end_session(&self, session: &str, why: EndReason);
}

pub trait TurnSink: Send {          // synchronous, in the turn's own task
    fn upsert(&mut self, p: WirePart, keep_children: bool);
    fn append(&mut self, part: &str, child: Option<&str>, delta: &str);
    fn checkpoint(&mut self, k: &KeptHandle, offset: u64, state: Value) -> Result<()>; // one txn, then ack
    fn native_session(&mut self, id: &str, persist: bool) -> Result<()>;
    fn usage(&mut self, u: UsageEvent);
    fn steer(&mut self, e: SteerEvent) -> bool;
    fn ask(&mut self, prompt: WirePart) -> PromptTicket;
    fn fail(&mut self, kind: &str, msg: String, setup: bool);
    // + delivery, retry, flush, title, recovery_context
}
```

**Known misfits:**
- **Claude:** permission prompts arrive through an HTTP bridge, which `turns` will own. Claude's self-started continuations go to `SessionEvents`.
- **ACP:** agents are built per session.
- **Codex:** interrupts return raw items, and its reaper reports usage outside any turn.
- **Chat code:** the 67 per-agent branches become `spec().caps` checks.

**Turns ↔ chats.** `chats` calls `reserve`, `launch`, `steer`, `interrupt`, `answer`, `compact`, `is_busy` and the restart calls. `turns` reports back through `TurnObserver::turn_ended`, which drains the queue, starts a continuation or applies a usage hold. `chat/mod.rs` splits roughly in half:
- To `turns`: the turn context, checkpoints, launch and interrupt, compaction, permissions, steering, leases, restart.
- To `chats`: wire JSON, the queue, forks, agent switch, settings, run notices.

**Runs ↔ compute.** The backend contract (`Backend`, `Fence`, `Handle`, `Observation`, …) moves out of the engine into `compute::api`, with `check`, `quote`, `prepare`, `launch`, `recover`, `observe`, `read_log`, `signals`, `cancel` and `cleanup`. A `RunSpec` replaces the clap args that backends read today. Most backends fit as-is. The openresearch rented-GPU adapter needs a rewrite of about 1k lines.

**Commands.** Every route becomes a type. One registry drives the HTTP routes, the MCP tools, `orx schema` and the generated `ui/src/api.gen.ts`.

```rust
pub trait Command: 'static {
    const NAME: &'static str;        // "runs.cancel": TS name and MCP tool name
    const METHOD: Method;
    const PATH: &'static str;        // never edited once shipped
    const AGENT: Agent = Agent::No;  // which agents may call it as a tool
    type Path: DeserializeOwned + JsonSchema;
    type Input: DeserializeOwned + JsonSchema;
    type Output: Serialize + JsonSchema;
    type Error: ErrorBody = ApiError;
    fn handle(cx: Cx, path: Self::Path, input: Self::Input)
        -> impl Future<Output = Result<Self::Output, Self::Error>> + Send;
}
```

- **Codegen:** schemars is already in `Cargo.lock`, and a ~120-line script generates the TS. No new npm dependency.
- **Errors:** the six error shapes become one typed union.
- **Events:** the 108 `emit(&str, Value)` sites become one `UiEvent` enum, with the same SSE bytes.
- **CLI:** calls `invoke::<C>()` instead of string paths.
- **Raw routes:** WebSockets, files and `/_orx/*` stay raw.

## What must not change

A new build of the binary doesn't replace everything at once. Open dashboard tabs, desktop windows, agents' `orx mcp` processes, keepers from the last server, and files on disk all outlive an update. So the reorganization may move the code that handles the items below, but their bytes stay identical. Module paths and type names are free to change. The store may be reshaped by a numbered migration, but this work needs none.

- Host disk layout, `::orx::` records, host protocol
- Keeper `owner.json` and per-agent state; the turn checkpoint shape
- Routes called by older or version-unchecked clients: `/api/v2/*`, the 409 refusal, `/_orx/*`, `/api/health`, `/api/internal/*`, `/api/app-window*`, `/api/pending-work`
- JSON the dashboard reads: fields may be added, never removed, renamed or made required
- Existing migration names; `settings.json`, `credentials.json`, `run-logs/`, share files
- Telemetry payloads, update manifests, the `openresearch-cli` app name
- CLI verbs agents call; rename only with an alias

Guards:
- `orx schema --check-frozen` checks the routes above against a committed snapshot.
- Codegen fails if a field that exists on `main` is removed.
- Every crate shares the workspace version, because the version handshake depends on it.

## Migration

Everything ships in **one PR**. Its commits run in the order below, and each commit builds and passes clippy, so reviewers can read it one commit at a time.

```mermaid
flowchart LR
  A["1 · Typed commands"] --> B["2 · Codex on the agent API"]
  B --> C["3 · Interfaces in place"]
  C --> D["4 · Extract crates<br/>bottom-up"]
  D --> E["5 · Handlers move<br/>into their crates"]
```

1. **Typed commands.** The trait and codegen, then errors, events, handlers by area, MCP tools and the CLI. Last, delete the hand-written types.
2. **Codex on the agent API.** Port Codex first and add a fake Codex server for e2e (only ACP has one today). The other agents follow only once these all pass:
   - Codex builds without the store or chats.
   - A turn streams the same output as on `main`.
   - Killing `orx up` mid-turn resumes from the checkpoint, with nothing duplicated or lost.
   - A steer is delivered exactly once.
   - Permission cards work during the turn and after a restart.
   - A crash between the database commit and the keeper ack replays cleanly.
   - Compaction works.
   - `restart.spec.ts` passes.
3. **Interfaces in place**, without moving files.
   - Helpers and settings move to `system`.
   - Wire types move to `agents::api`, the backend contract to `compute::api`, and the SSH plumbing toward `remote`.
   - Add `TurnSink` and `TurnObserver`.
4. **Extract crates bottom-up:** `system → store → account → remote → compute → agents → projects → runs → turns → chats`; `orx` is what is left. Known blockers:
   - `config.rs` splits five ways.
   - `system` needs a `test-hooks` feature, because `#[cfg(test)]` doesn't cross crates.
   - `build.rs` splits per crate.
   - `include_str!`, `embed_migrations!` and `RustEmbed` paths change, and so do workflow paths.
5. **Handlers move** from `up.rs` into the crate that owns them. `up.rs` ends as a ~3.5k-line shell.

**Landing it.**
- **Conflicts.** The PR touches nearly every file, and `up.rs`, `chat/mod.rs` and `api.ts` change in about 8 PRs a day. So `main` freezes for the final rebase and merge, announced ahead.
- **Order of commits.** Behaviour changes come before the moves, so a bisect separates them.
- **Evidence.**
  - A script diffs every route's response between `main` and the branch.
  - The full e2e suite runs locally, beyond what the merge queue runs.
  - Release-build smoke tests check embedded paths on all three platforms.

**If something goes wrong:**
- **Restart mid-update:** no commit changes stored bytes, so any build adopts the previous one's work.
- **Older peers:** the CLI and remote workspaces are version-locked, and everything else they call is frozen above.
- **A bad merge:** reverting the one PR restores `main` exactly.

## Settled details

- **Declaring commands:** each command is a struct implementing `Command`, listed in a plain `macro_rules!` registry. No proc-macro crate.
- **Generated files:** `ui/src/api.schema.json` and `ui/src/api.gen.ts` are both committed. They are regenerated, never edited by hand, and marked `linguist-generated`.
- **Staleness check:** runs in the merge queue, which already builds `orx` for e2e. PR CI adds no build.
- **Dashboard state:** `WorkspaceState` stays in `orx`, and the store persists it through its generic JSON accessor.
- **Usage and cost:** token usage lives in `agents`, run spend in `runs`. The combined usage views are commands in `orx`.
- **Public-IP lookup:** the ipaddress.to call in `up/network.rs` is already on the storage egress list (the remote network check). It stays with its handler.
- **Package name:** `openresearch-cli` stays. The installer, update receipt and User-Agent depend on it.

## What shipped

| Crate | Lines |
|---|---|
| `orx` (`src/`) | 41k, of which `up.rs` 2k |
| `chats` | 22k |
| `turns` | 6.7k |
| `runs` | 23k |
| `projects` | 13k |
| `agents` | 35k |
| `compute` | 17k |
| `remote` | 10k |
| `account` | 5.4k |
| `store` | 12.5k |
| `system` | 3.5k |
| `api` | 0.3k |

Where it differs from the plan:

- **A twelfth crate, `api`,** holds the `Command` trait and the shared error types, so handlers live in the crate that owns them. Each crate's commands declare their own context type (`chats::commands::Cx` and so on); `orx` builds it from its state with a `From` impl, and needs only orx can answer go through a small `App` trait in that crate. The registry, schema, MCP tools and CLI `invoke` stay generic in `orx`.
- **Calls up the stack** take what they need as values when a crate starts (`chats::Deps`, the commands' `Wiring` structs, compute's `RunEnv`). The `Hooks` traits that remain are implemented in `src/wiring.rs` and installed in `main`. Crate events (`TurnEvent`, `ChatEvent`, Overleaf's `LiveEvent`) convert into `UiEvent` in `src/ui_event.rs`, on one channel, so SSE order and bytes are unchanged.
- **Some run types stay in `store`:** run rows, `Phase`, `LaunchSpec`, `Contact` and the Slurm defaults, because the store's own queries read them. Prices moved to `compute` and are stored through the generic accessor.
- **Raw routes that stayed raw:** share, publish and import (bytes and JSON on one route), and the run monitor and view routes (ETag and 304).
- **The frozen guard** finds routes by reading `.route(…)` calls in the source, so it works only in a checkout; building every router would need the whole server state.
- **E2E fakes** now cover Claude and Cursor as well as Codex.
- **The driver boundary is `TurnHost` and `SessionHost`,** not `TurnSink` and `SessionEvents`: a driver reports what the agent did and names each steer's fate, and `turns` keeps the retry budget, commits, the steer queue and permission cards. Both live in `agents::contract`, not `agents::api`; the plan's rules and sketch above keep the planned names.
