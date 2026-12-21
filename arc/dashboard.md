# The dashboard

`orx up` is the long-lived web server behind the dashboard, with a React app in front of it. The app's API has no accounts and no login, so its safety rests on who can reach it. The server is the store's only writer, but not the only actor: CLI commands and agents change state through it while the page is open, and the page has to show their changes as they happen.

## What `orx up` hosts

`orx up` (`src/commands/up.rs`, `src/commands/up/`) binds `127.0.0.1` on a fixed default port, one server per data directory ([storage](storage.md)). It serves the built app, a JSON API under `/api` and an event stream, and owns the work that needs a resident process:

- the chat host: agents, turns, queues, pending approvals ([agents](agents.md));
- terminals over websockets: project terminals in keepers that outlive a reload or restart ([restarts](restarts.md)), and the short PTYs of setup and sign-in flows;
- file serving for the editor, previews and artifacts;
- the run engine ([experiments](experiments.md));
- remote workspace gateways ([remote](remote.md));
- background passes: agent detection, model catalogs, cleanup sweeps.

The same server runs inside the desktop app, headless for the CLI, and as a persistent remote host.

**It does not host the jobs.** Each run's wrapper is its own process, so a dashboard can stop or restart without losing a job ([experiments](experiments.md)).

## The loopback guard

Loopback keeps other machines out, but not pages open in the user's browser. **Every request passes one guard** (`src/commands/up_remote.rs`):

- **Host** must name a loopback address or `localhost`, which defeats DNS rebinding.
- **Any method but GET, HEAD or OPTIONS, and any websocket,** is refused when `Sec-Fetch-Site` says `cross-site`, and its `Origin`, when present, must be the server's own. A websocket must send an `Origin`.
- **Responses** forbid MIME sniffing and referrers. HTML also forbids framing; other types stay frameable for same-origin file previews.

So GET handlers must not change state. No route sends CORS headers, so a cross-site page can fire a read but never see the answer. A request without an `Origin` is a non-browser client on the same machine, which already has the user's privileges.

`orx up --host 0.0.0.0` opts into a trusted private network, such as a headless workstation driven from a laptop; anyone on that network can use the dashboard. orx's own clients still use `127.0.0.1`. The guard then also refuses any peer outside the loopback, RFC 1918, link-local and CGNAT IPv4 ranges, and accepts a Host only when it is `localhost` or a literal address in those ranges, so DNS rebinding still fails.

Signing in to alphaXiv runs in the server, which tells the page where to approve it; signing in to OpenResearch runs `orx login` in a terminal the page reads. A page that reached the server by another address than loopback, or a server inside SSH, gets alphaXiv's link and code for the device grant ([remote](remote.md)) rather than a redirect its browser cannot follow.

The only extra origin accepted is the dev UI server's, `ORX_UI_DEV_ORIGIN`, which must be loopback HTTP; a remote workspace's own gateway port refuses it. Terminal websockets re-check same-origin in the handler with no allowance.

Credentials stack on top: `/api/internal/` needs a token issued to that agent ([agents](agents.md)). On a persistent remote host every other path but the `/api/v2/` discovery hello needs a live attachment's bearer or the server's own token, which its agents hold; either reaches every route but those an SSH workspace forbids ([remote](remote.md)).

**Project files are untrusted content on the dashboard's origin.** `src/commands/file_serve.rs` gives SVG, HTML and XML a sandboxing CSP, so agent-written markup cannot script the API; new routes serving project bytes go through it.

## API conventions

Errors are JSON with a message the UI can show. The store is synchronous SQLite, so handlers move file walks, Git, archive building and other slow work onto blocking threads. Work a CLI command could race reaches the server through its API, which coordinates it with leases and claims it keeps in memory ([storage](storage.md)).

**No request waits on the network for long.** WebKit gives up on a response after a minute of silence, and a closed request must not cancel half-done work. Work that waits on the network, such as opening a shared project or publishing a run, runs as an operation: a request with `background=true` answers at once with an id, and the page polls it for progress and the result. Operations live in memory, so a restart loses them and the poll says to try again.

## Live state

Each window holds one WebSocket, `/api/events/ws`, and subscribes every workspace it shows to that machine's events (`ui/src/eventSocket.ts`). A browser allows an origin six HTTP connections across all its windows, so a stream per workspace could take them all and leave every other request waiting. `ready` for a machine is the page's only evidence that its server is up; `down`, or the socket closing, starts the offline timer. Three sources feed each stream:

| Source | Carries | If a subscriber falls behind |
| --- | --- | --- |
| per-subscriber diff of the store and run logs, on a short interval | projects, experiments, artifact pings, log bytes, update status | a small channel backpressures the loop; log bytes per tick are capped |
| engine event bus | run and host changes, run monitors, engine log growth | re-reads recent runs from the store |
| chat host broadcast | chat state, harness sign-in and catalogs, data-directory moves, Overleaf sync | the server sends `resync.required` |

**Only the diff sees writes that raise no event**, so polling the store stays necessary. Events patch queries already loaded; the baseline comes from the queries themselves, and chat events are edge-only, with no replay on connect.

**A window falls back to one EventSource per workspace only where that would work.** Two failures to open the socket in a row, each with the server's own `/api/events` answering in between, mean the server predates the socket or something on the way blocks it. The window then opens `/api/events` per workspace, and keeps trying the socket so it can move back. A server that stays down or is still starting answers neither, so it causes no fallback.

**A listener that serves `/api/events` serves `/api/events/ws`.** The page tries the socket rather than asking for a capability, so a listener offers both or neither. Frames (`crates/remote/src/events/frames.rs`) are a shipped contract: both ends ignore types and fields they don't know.

**A gap is repaired by refetching.** Reopening a stream, after a drop or a hidden workspace, and `resync.required` refresh the live query families (`ui/src/queries/invalidation.ts`). Overlapping repairs share the current refresh and request one follow-up for gaps reported during it. A query that renders live data belongs in that list.

**The sidebar is pushed, not re-read.** One task in `orx up` turns each chat event that can change a sidebar card into `chat.sidebar`: the changed cards and both sections' counts. The page places each card in the lists it holds, and Done loads its chats only when opened or hovered. A server whose sidebar pages carry no `totals` sends no cards, and the page re-reads the lists instead.

## Serving the app

A release binary embeds the built app, so the binary is the whole product; a release build fails if the app was not built first.

In development, Vite serves the app and proxies to a backend (`ui/vite.config.ts`), presenting same-origin browser requests as the backend's own origin so they pass the guard and the terminal check.

## The app

The dashboard is a React app with file-based routes (TanStack Router, `ui/src/routes/`) and **TanStack Query as the single store of server state** (`ui/src/queries/`). Components read through queries and write through the workspace's API (`ui/src/api.ts`). Only the log viewer's window (`ui/src/logWindow.ts`) and layout's write-behind copy hold server data outside it.

- **Events update the cache.** Entity events are written into matching queries, keeping the newer `updatedAt`, and a read that overlapped a live event is repaired instead of overwriting it (`ui/src/queries/live.ts`). Other events invalidate query families. A query keyed by a commit hash is immutable and never invalidated.
- **A run's monitor streams by basis.** A run carries its monitor's summary; a view that loads the whole monitor follows `run.monitor` events, which extend the cached copy only from the revision they name, and anything else makes the page read it again ([experiments](experiments.md)).
- **Optimistic writes are defined once** (`@clo/react-mutation`; the client in `ui/src/queries/mutations.ts`, each definition beside the queries it changes): a definition takes the workspace it writes to, applies its change to the cache, and rolls it back and refetches if the server refuses. A chat's settings writes and sends run in order through `workspace.chat.serialize`.
- **Writes invalidate by URL.** A successful write invalidates the families mapped to its path in `ui/src/queries/invalidation.ts`; a new write route that changes rendered data needs an entry there or an event.
- **A workspace is one machine** (`ui/src/workspace.tsx`, `ui/src/Machines.tsx`): its own immutable API base path, lifetime-scoped keys and memory-history router. Every machine shares one QueryClient, so a view across machines reads one cache; keys never omit their workspace scope. A remote machine's requests go through `/_orx/workspaces/<session>/` on the same origin ([remote](remote.md)).
- **One shell, a pane per machine** (`ui/src/components/Shell.tsx`): the sidebar, header, status strip, banners and the way into Settings mount once and belong to this computer; only the pane beside them is per machine. No machine is selected: the open route decides which pane shows, the browser URL is that route, and the history entry's state names its machine, so Back and a reload return to a remote chat. Settings always opens on this computer and picks the machine it configures. A page served by a remote's own `orx up` has one machine and no switching.
- **A hidden machine** keeps its cache, route, drafts and event stream, so the inbox lists every machine's chats live and returning paints immediately. Every remote session in the window gets a workspace, opened or not. Reads, writes, streams and resource URLs stay bound to the machine that made them. Replacing the data directory, or a remote session resolving to a different database, disposes the lifetime and aborts its requests.
- **Layout is server state too.** Per-project tabs and each machine's last location live in its store, and the app-wide sidebar and panel widths in this computer's (`ui/src/workspaceState.ts`, `src/workspace_state.rs`), saved in the background and flushed when the page hides, so the browser and the desktop app reopen where the user left off. Resuming checks that the location still exists (`ui/src/routeResume.ts`).
- **The server projects, the page renders.** What a view shows that depends on several records, such as which runs sit above a chat's composer, comes from one server projection that every window and the event stream share; the page never derives it from runs and turns it holds.
- **Chat search** reads the index on the workspace's own machine only while open, and pages results ([storage](storage.md)).

The desktop app's window adds what only it can do ([desktop](desktop.md)).

## Design tokens and text

`ui/scripts/check-styles.mjs` and `ui/scripts/check-i18n.mjs` enforce the token and catalog rules in `AGENTS.md`; every locale carries the base locale's keys with the same placeholders. No lint covers interpolation: call sites wrap values with the isolate helpers in `ui/src/i18n.ts`, so a name or number cannot reorder the sentence around it.

## Restarting into an update

**A server relaunches into a new binary only when that interrupts nothing** (`src/commands/up/server/restart.rs`). Without a restart, a long-lived `orx up` keeps launching runs on old code. What it keeps alive it hands to the next server ([restarts](restarts.md)), so only work it would cut off holds it back.

A terminal or headless `orx up` with automatic updates tries by itself once a deferred update is due or a newer binary is on disk ([desktop](desktop.md)). The desktop app's server restarts only when the page asks through `POST /api/update/restart`, and a busy server refuses. A persistent remote host does neither.

Blocking work is any API request whose response is still being sent, a setup or sign-in terminal, a data-directory move, a remote install, and the turns, queued messages and approvals of chats whose turn would not resume on a kept agent. Event streams and the CLI's `hello` neither count nor wait, because a page holds its stream for as long as it is open.

1. Stop admitting new requests; they wait.
2. If blocking work remains, reopen admission and try again later.
3. Commit. Admission never reopens and no new turn starts, so nothing begins on old code that a new process would have to adopt.
4. Hand off: kept children stay running, turns that resume are let go at their last checkpoint, the rest stop as for a quit, and leases are released. Gateways close, the install lock is released, and any deferred update installs. A failed install relaunches on the current version and backs off instead of looping.
5. Relaunch. The page polls update status until `instance` changes, then reloads.
