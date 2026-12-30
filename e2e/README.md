# End-to-end tests

Playwright drives the real dashboard against the real `orx up`: the Rust server, its SQLite
store, Git worktrees, the chat host, `orx exp run` and the run engine. Only what orx
does not own is faked.

```text
Playwright worker ─┬─ browser ──────────────► orx up (this checkout, debug build, ui/dist)
                   │                           HOME, XDG and TMPDIR in /tmp/orx-e2e-*
                   │                           PATH=/usr/bin:/bin:/usr/sbin:/sbin
                   ├─ agent scripts ◄── turn ── fake ACP agent (src/fake-agent.ts), which
                   │   (src/agent.ts)   holds    orx spawns as it spawns any ACP agent
                   ├─ run scripts  ◄─── run ─── fake local run (src/fake-run.ts), which
                   │   (src/run.ts)     holds    orx-host runs as an experiment command
                   └─ outside ◄──────────────── OPENRESEARCH_API_URL, and HTTP(S)_PROXY for
                       (src/outside.ts)          everything else, refused and recorded
```

```sh
node e2e/run.ts                       # build orx and the dashboard, fetch the pinned release, then run every spec
node e2e/run.ts chat.spec.ts --headed # arguments pass through to Playwright
pnpm --dir e2e exec playwright install chromium   # once, and after a Playwright upgrade
pnpm --dir e2e report                 # the last run's traces and logs
ORX_E2E_KEEP=1 node e2e/run.ts        # keep each server's /tmp/orx-e2e-* sandbox
```

Each test's report carries `browser.log`, `orx.log`, `agent.log` (every ACP message) and
`outside.log`. A failed test keeps its own server's sandbox.

## Writing a spec

Import `test`, `expect`, `send` and `composer` from `src/test.ts`.

- **One server per worker, one project per test.** The `project` fixture gives the test a
  blank project on the worker's onboarded server; tests share nothing else. A test that needs
  onboarding or a restart takes a server of its own from `launchOrx()`.
  `launchOrx({ appWindow: true })` starts it as the desktop window does, `orx up --app-window`
  with the test holding its stdin, so the browser page stands in for the window's.
- **Script the agent before the prompt.** `agent.script(match, steps)` plays `steps` for the
  next prompt containing `match`: `say`, `think`, `run` (a shell command through orx's terminal),
  `hold` and `exit`. A `say` can report what the agent was really given: `{model}`, `{mode}`,
  `{earlier}` and more, listed where its fake calls `fillIn`. A test fails if a script went unused or a prompt matched none.
- **Hold instead of timing.** `await agent.reached(name)` waits until the turn stops at
  `{ hold: name }`; `agent.release(name)` lets it go on. Local experiment runs use the same
  pattern via `runs.script(steps)`, `await runs.reached(name)` and `runs.release(name)` — never
  `mkfifo` or sleeps. Assert what the page shows in between.
  Background poll, retry and lease timers in orx go through `system::clock::paced`, so the suite
  can speed them up.
- **No uncaught browser errors.** Any `pageerror` fails the test automatically.
- **Arrange through the API, act in the browser.** `orx.onboard()` and `orx.createProject()`
  set up what the test is not about, through the routes the dashboard calls; the journey itself
  clicks and types.
- **Nothing leaves the machine unlisted.** A test fails on any request off the machine that
  `listedEgress` in `src/outside.ts` does not name. A new kind of traffic is a product decision: ask
  before adding it to `listedEgress`.

`event-socket.spec.ts` also meets older builds. Those journeys skip unless `ORX_E2E_OLD_BINARY`
names an `orx` from before the event socket (a debug build of `6de967b2`), or
`ORX_E2E_OLD_SOCKET_BINARY` one whose socket takes no requests (`787381b7`), each with its `orx-host`
beside it and made in its own checkout with its own `ui/dist`, so all builds carry one version and
read one store. Its journeys about browser connections also run in WebKit, with
`node e2e/run.ts event-socket.spec.ts --browser=webkit -g "seven machines|first three upgrades|pictures of a machine|files on their way"`.

`pnpm lint` in the repo root rejects the ways a spec hides a race or mocks the app, as alphaXiv's
`no-e2e-race-hiding` does: no `waitForTimeout` or sleeps (including `setTimeout` inside inline
payload strings), no `mkfifo`, no `route.fulfill`, no ad-hoc `.shots` / `ORX_E2E_SHOTS` captures,
no `toPass` retries, no `networkidle`, no `force: true`, no serial mode, no unconditional skip.
It also rejects a test that never checks something shown on screen, and an `expect` on the chat API, a
server response, a log, a file or the database: reload the page, or have the fake agent say what it was
given. `expect.poll` may still read those to wait for a moment the screen does not show.
`run.ts` checks e2e for these before it runs the tests.
Wait for state; when the product itself waits on a timer, give that one assertion a timeout and
say which timer.

## Older builds

`older_supported_formats.json` maps each compatibility test to the last release that needs it, `current` while this
build still writes the format. `upgrade.spec.ts` starts on each row's `release`, leaves work
unfinished and restarts into this build. It also compares the files and keys this build stores for a
finished run (for a hosted service, its stored handle) with the last row, and when they differ says which row to add. It can't see a change of meaning, or one to
the files of a cancelled run, saved logs, signals or the SSH registry: add a row for those yourself.

```sh
node e2e/compat.ts                  # each test, what it protects, the last version that needs it
node e2e/compat.ts --oldest 0.4.0   # where to delete once 0.4.0 is the oldest supported version
```

No test has an older build read runs this one stored, so three rules rest on review:

- A new field is optional.
- A file whose presence decides whether a run may start is never renamed: an older reader would take
  its absence for a run that never started.
- Local runs on Windows and process identity on macOS keep their formats too.

## The desktop window

The desktop app is a webview over this same dashboard and server, so the browser covers all but
the window itself: the native menu, zoom, window controls, system dialogs and link routing. Only
what a user can see nowhere else belongs in `desktop.spec.ts`, which runs in CI's `windows` job
and skips on other systems. `src/desktop.ts` reads and presses system dialogs through UI Automation.
Playwright attaches to WebView2 with `chromium.connectOverCDP`, on the port that CI sets in the
registry (`Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments`), since WebView2
ignores `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` when the app runs as an administrator.
WKWebView on macOS has no WebDriver for third-party apps, and WebKitGTK on Linux needs the app to
opt into automation before `WebKitWebDriver` can attach.
