# Reorganizing orx into layered crates

Status: proposal, decisions agreed 2026-12-14. Measured on `main` @ 0f6ac920.

## The plan

Split the 176k-line crate into eleven workspace crates. Each crate may use only the crates below it, and the compiler enforces that.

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
| Agent interface | Port Codex onto it in a spike before calling it final |
| `chats` would be 30k+ lines | Split the turn loop (`turns`) from chat state (`chats`) |
| openresearch.sh code | An `account` crate, the one door to our servers |
| SSH for remote workspaces | A `remote` crate below `compute` |
| Hand-matched API types | A typed command table that generates the TS client, done first, in one PR |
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

- **Plugins never touch the store.** Agents get their data in `TurnInput` and send changes back through `TurnSink`. `runs` stores compute's `Handle` and `LaunchSpec` as JSON without reading them.
- **`account` is the only path to openresearch.sh and alphaXiv.** That includes a user's search text sent to paper APIs. Calls to cloud providers stay in `compute`, GitHub and Overleaf in `projects`, and agent downloads in `agents`.
- **Callbacks use traits defined in the lower crate.** The crate above implements them: `agents::TurnSink`/`SessionEvents`, `turns::TurnObserver`, `compute::Fence`/`HostAuth`.
- **`store` knows rows, not product types.** The startup import and the legacy upgrade move up to `orx`.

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

```mermaid
flowchart LR
  A["1 · Typed commands<br/>one PR"] --> C["3 · Interfaces in place"]
  B["2 · Codex spike"] --> C
  C --> D["4 · Extract crates<br/>bottom-up"]
  D --> E["5 · Handlers move<br/>into their crates"]
```

1. **Typed commands, one PR** (~10–12k lines).
   - Commits in order: the trait and codegen, errors, events, handlers by area, MCP tools, CLI, deleting the hand-written types. Each commit builds.
   - A script diffs every route's response between `main` and the branch, to show no behaviour change.
   - Rebase daily, with a short freeze on `up.rs` and `api.ts` announced a day ahead.
2. **Codex spike.** Port Codex onto `agents::api`, with a fake Codex server for e2e (only ACP has one today). It passes when all of these hold:
   - Codex builds without the store or chats.
   - A turn streams the same output as on `main`.
   - Killing `orx up` mid-turn resumes from the checkpoint with nothing duplicated or lost.
   - A steer is delivered exactly once.
   - Permission cards work during the turn and after a restart.
   - A crash between the database commit and the keeper ack replays cleanly.
   - Compaction works.
   - `restart.spec.ts` passes.

   If a check fails, fix the interface first.
3. **Interfaces in place**, without moving files.
   - Misplaced helpers and settings go to their `system` homes.
   - Wire types go to `agents::api`, the backend contract to `compute::api`, SSH plumbing toward `remote`.
   - Add `TurnSink` and `TurnObserver`. This is the one behaviour change in this step.
4. **Extract crates bottom-up:** `system → store → account → remote → compute → agents → projects → runs → turns → chats`; `orx` is what remains. Each PR is a move only. Known blockers:
   - `config.rs` splits five ways.
   - Tests need a `test-hooks` feature on `system`, because `#[cfg(test)]` doesn't cross crates.
   - `build.rs` splits per crate.
   - `include_str!`, `embed_migrations!` and `RustEmbed` paths change, and workflow paths with them.
5. **Handlers move** from `up.rs` into the crate that owns them. `up.rs` ends as a ~3.5k-line shell.

**If something goes wrong:**
- **Restart mid-migration:** no step changes stored bytes, so any build adopts the previous one's work.
- **Older peers:** the CLI and remote workspaces are version-locked. Everything else they call is frozen above.
- **A bad interface:** step 3 changes no file locations, so it reverts cleanly.

## Open items

- **Needs a yes before the typed-commands PR:**
  - the exact `Command` shape;
  - the `orx schema` format;
  - checking in the generated files;
  - a debug build in Rust CI.
- **Small homes still to settle:** `workspace_state.rs`, and the split between per-agent usage and run spend.
- **Egress check:** the ipaddress.to lookup in `up/network.rs` needs checking against the storage egress list.
- **Out of scope:** renaming the `openresearch-cli` package.
