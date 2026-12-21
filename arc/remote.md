# Remote machines

Research runs where the GPUs are, on machines reached over SSH. orx brings the dashboard and the run engine there without listening on a public interface and without asking for anything SSH does not already hold. On-disk and wire formats are frozen in [FROZEN.md](../crates/orx-host-proto/FROZEN.md); the run lifecycle belongs to [experiments](experiments.md).

**orx binds only loopback unless the user asks.** Servers stay on `127.0.0.1` and SSH carries the user to them; `orx up --host` is the user's own opt-in for a trusted private network ([dashboard](dashboard.md#the-loopback-guard)). Inside an SSH session, plain `orx up` prints the `ssh -L` command to run on the laptop (`crates/system/src/ssh_session.rs`), and the rest of this essay automates that command.

## A remote workspace

The laptop's dashboard opens a remote machine as a workspace, from a host saved in Connect to remote ([saved hosts](#saved-hosts), `crates/remote/src/gateway.rs`): `/_orx/workspaces/<session>/…` on the laptop's origin → the session's gateway → SSH forward → remote `orx` on its loopback. `orx up --remote` serves the same routes on a loopback gateway port of its own.

- **The laptop serves the UI.** Only `/api` reaches the remote, which runs a build of the laptop's protocol ([one protocol](#one-protocol-on-both-ends)).
- **The session holds the credential.** The gateway adds the bearer token to API requests, events, file resources and websockets, and drops the browser's own credentials; the page never sees the token. The local API's guard protects these paths ([dashboard](dashboard.md)).
- **The laptop relays events.** The page subscribes to a session on the laptop's one event socket, and the laptop reads that remote's `/api/events` for it (`crates/remote/src/events/relay.rs`), so remotes add nothing to the browser's [connections](dashboard.md#live-state), and one from before the socket works the same. A stream silent for a minute while the laptop is awake is cut and reopened. Time asleep doesn't count, or waking would cut every stream.
- **Accounts stay on the laptop.** The gateway answers account and paper library routes itself. Agent installs and sign-ins belong to each machine, and agent setup runs on the host from an allowlist (`crates/agents/src/setup/flow.rs`).
- **The laptop lends its alphaXiv sign-in to the host's agents.** While attached, it forwards a short-lived access token on a route outside `/api`, so no page reaches it. The refresh token never leaves the laptop, because two machines refreshing one sign-in retire each other's tokens; a host's own sign-in wins over a lent one. Signing out on the laptop withdraws it; detaching does not, so a host keeps it until it expires (`crates/account/src/alphaxiv.rs`).
- **A host signs itself in with a code.** alphaXiv sends a sign-in back only to a browser on the machine that started it, so `orx login` inside SSH shows a link and code to approve on any device instead.
- **The host refuses what only makes sense locally:** those account routes, file pickers, self-update, data-directory moves, the general settings command runner. A route that acts on the machine in front of the user joins the forbidden list in `src/commands/up/server/guard.rs`.

**orx never runs a remote binary another user could have replaced.** It resolves `orx` once through the login environment and then runs that exact path, so a non-interactive `PATH` cannot pick another binary. A candidate must be owned by the user or root, with neither it nor its directory writable by anyone else. A rejected candidate is reported, not treated as missing, and a repairing `chmod` runs only when the user asks. Installing `orx` is a step the user confirms, with its paths visible and changeable; updating it follows the agreement recorded per host ([one protocol](#one-protocol-on-both-ends)).

## Saved hosts

**orx reaches every host through its own `ssh -F` file and never edits the user's SSH configuration** (`crates/remote/src/ssh/hosts.rs`), which may be read-only, as a Nix-managed `~/.ssh/config` is. The generated file includes the hosts saved in orx, then `~/.ssh/config` and the system file, so plain `ssh` and orx resolve every other alias alike.

- **A host is added the way the user already reaches it:** a hostname, an alias, `user@host:port`, or a pasted `ssh …` command, which becomes the `Host` block that makes `ssh <alias>` connect the same way. Options that shape one session (forwards, a remote command) are dropped; options orx can't keep are refused by name.
- **The alias stays the key.** Engine state, the auth breaker, the route pin and compute settings all name a host by alias, so a saved host is indistinguishable from a configured one. An alias saved in orx means one thing in both lists, so a conflicting second definition is refused; a saved alias overrides the same alias in `~/.ssh/config`, for orx only.
- **Forgetting a remote never stops its host.** A saved remote stays listed until the user forgets it, which ends its session and leaves the [persistent host](#the-persistent-host) running.
- **Two lists, one file each:** `remotes` for Connect to remote, `compute` for SSH and Slurm compute, which also lists `~/.ssh/config`. A machine for agents and one only for runs are set up in different places, each pointing at the other.
- **Passwords are saved, one try at a time.** A password or key passphrase that let a login through is kept in the system credential store under the alias (`crates/system/src/keychain.rs`); one-time codes and host-key answers never are. A saved answer is offered only within one login attempt, a failed login forgets it, Linux without `secret-tool` asks every time, and the [auth breaker](#transport-and-the-auth-breaker) still opens on failure (`crates/remote/src/transport/askpass.rs`).

## The persistent host

**The remote server is a persistent host: a detached `orx up` that outlives any SSH connection,** because a laptop closing its lid must not stop the agents and runs on that machine (`src/commands/remote_host.rs`). Its control channel is a Unix socket, so it runs only on Unix.

Attaching, all over SSH:

1. `orx remote-host ensure` reports the running host or starts one.
2. One `ssh -L` child forwards a local port to the host and runs `orx remote-host attach`, which registers a fresh token on the control socket, so the forward and the attachment die together.
3. The laptop checks version, protocol and instance through the forward, then routes traffic with the token.

The rules around it:

- **One host per remote data directory.** It holds the engine lock ([storage](storage.md)), and a start lock serializes `ensure`. Locks and descriptor sit beside the data directory while the socket is node-local, so on a shared home a host on another node blocks a second start rather than accepting attachments.
- **A same-user control channel.** The host checks the peer's user ID on every connection and refuses a socket path that is a symlink or someone else's; the socket sits in an owner-only directory. The descriptor names the instance, its port and its versions.
- **Attachments are live credentials.** The token travels on SSH stdin, never a command line. The host keeps its digest and accepts it only while the attachment heartbeats, so it dies with the SSH connection; the laptop then reattaches with a new one. Agents and the CLI on the host hold credentials of their own ([agents](agents.md)).
- **Instances are named.** A laptop that finds its host gone does not quietly start a new one, which would hide that the old host's in-flight turns are gone. Starting a new host is the user's explicit choice.
- **Stopping shows what stops.** A stop request carries the activity the user reviewed (turns, queued messages, approvals, jobs, attached laptops). If any of it changed, the host refuses and shows the new picture.

## One protocol on both ends

**A laptop and its remote connect when they speak the same dashboard protocol.** The laptop's UI drives the remote's `/api`, and canary ships many builds a day, so any two builds of one protocol work together on a best-effort basis and a deliberate break bumps the protocol.

- **`DASHBOARD_PROTOCOL` changes only on purpose** (`crates/remote/src/gateway.rs`). Within one protocol the remote's `/api` only grows, as the local one does for pages left open: `ui/scripts/api-gen.mjs --check` fails a change that breaks the API open dashboards use unless the same change bumps the protocol, which `orx schema` records in `ui/src/api.schema.json`. A break in the host's control channel bumps it too; `CONTROL_PROTOCOL` stays published for laptops already shipped.
- **Another protocol is refused until the side behind updates.** The laptop reads the protocol from the running host's descriptor or the installed binary (`orx version --dashboard-protocol`) and compares builds to tell which side is behind: an older remote is updated, or offered Update when the user has not agreed; a newer one says this computer needs updating.
- **Within one protocol, connecting never waits on an update.** An older remote connects at once and then updates in the background when the user agreed, or is offered Update otherwise. A newer remote connects, and this computer's own update covers the gap. orx never installs an older build over a newer one.
- **The user agrees once per host.** Adding a machine for agents asks to keep it on this computer's version (`matchedRemotes` in the settings, keyed by alias). Choosing Update on a host saved without it records the same agreement.
- **Updating the laptop updates its remotes.** The first `orx up` of a new build installs that build on every agreed saved remote it can reach without a prompt and restarts each running host into it, with its work kept ([restarts](restarts.md)); open workspaces do the same as they reconnect.
- **The remote checks every request.** The gateway names its protocol (`x-orx-protocol`) and build (`x-orx-build`) on every `/api` request. A host accepts its own protocol and refuses another with a message naming the side to update; a request without a protocol, from a laptop shipped before it, must carry the host's exact build, and one with neither is refused, as `orx up` refuses another CLI version ([storage](storage.md)). `/api/health` answers every build so a laptop can tell which side is behind, and the host keeps the descriptor and health fields shipped laptops read, so one of those is refused rather than offered a downgrade.
- **An open page follows its server.** A local page whose server reports another protocol than the one it was built with reloads.
- **Host protocol** (`crates/orx-host-proto`): Hello requires the exact version and binary SHA. The engine uploads its own `orx-host`, so `serve` never skews; only wrappers and files outlive a version.

**Installing or updating a remote puts the laptop's own build there.** Only production builds ([desktop](desktop.md)) install: a stable laptop runs the release installer for its version, and a canary, which shares its version number with a stable release and counts as newer than it, downloads its own headless CLI from the canary release, checks it against the published SHA-256 and the protocol it reports, and renames it over the binary path the stable installer would use. Both installers stage beside the binary and rename, so an install cut off midway leaves the old binary or the new one. The probe also reads the remote's build ID (`orx version --build-id`, the version or canary tag), so a build already in place is not installed again and the dashboard can say which build a host runs. Old canaries are pruned, so a laptop whose build is gone installs the latest canary when it speaks the same protocol and asks the user to update otherwise. A development build installs the latest canary the same way, and otherwise needs a binary of the same branch.

## orx-host

**A host keeps files and one wrapper per run; there is no daemon to install, upgrade or restart.** `orx-host` (`crates/orx-host`) drives SSH, Slurm and OpenResearch box runs on Linux and macOS, needing only `/bin/sh`, Bash, tar and coreutils there. Releases embed it, named by SHA-256, so one root holds several versions and the SSH bootstrap (`crates/remote/src/transport/ssh.rs`) uploads each once.

A root, `~/.orx/engine` or `<remote root>/engine` beside the 0.2.x run directories, holds the binaries, content-addressed source archives and one directory per run; FROZEN.md defines every file in it.

Two roles run from that binary:

- `orx-host serve`: one per SSH session; dies with it. It answers length-prefixed JSON frames on stdio, out of order. Observation is a long poll: the engine sends its last summary of each watched run and the host answers when any differs, so the host keeps no journal to replay.
- `orx-host wrap`: one per run, in its own session; outlives SSH and `orx up`.

Their rules:

- **A launch only publishes.** `serve` answers once `launch.json` and the pinned source are on disk; the wrapper unpacks the source into `repo/` before it starts the payload, under its lock and with no deadline, and a cancel stops the unpacking. A run that can't start ends with a receipt saying why. On Slurm the unpacking runs on the compute node, inside the allocation.
- **At most one start.** The wrapper creates `started` exclusively and fsyncs it before spawning the payload. Its presence forbids another start, even if a crash prevented the spawn, and a dead wrapper never authorizes a rerun.
- **Receipts are whole,** so an NFS reader sees all of one or none. Failing to read, parse or inspect is uncertainty, never absence or a verified stop.
- **Identity bounds what a host can prove.** Process checks and signals run only on the recorded node and boot. A new boot on that node proves the old execution ended; another node proves nothing about local PIDs.
- **The kill set** is the wrapper's descendants (it is their subreaper on Linux), every same-user process carrying the run's tag, and every process already seen. A scan is complete only while the wrapper lives and no candidate was unreadable. On macOS some processes, Apple's own binaries among them, show others an empty environment, so once the wrapper is gone no tag scan there is complete and a dead wrapper leaves its run unreconciled.
- **Updates never touch a running wrapper.** It keeps its code until it exits, and a newer `serve` reads its receipts unchanged.
- **Host locks are `fcntl` locks** on run-directory files, so a shared filesystem must honor them across nodes.

## Slurm authority

**The login node never judges liveness,** because `serve` runs there and the payload runs on a compute node it cannot see. The batch script execs `orx-host wrap`, and receipts cross the shared filesystem. Evidence, strongest first (`crates/orx-host/src/server.rs`, `crates/compute/src/adapters/slurm.rs`):

1. `exit.json` on the shared filesystem: the outcome.
2. `squeue --states=all`: starting, running, or terminal until `MinJobAge`.
3. `sacct`: jobs `squeue` forgot.
4. A terminal scheduler state with no receipt after a grace period for filesystem visibility: cancelled, failed or lost, never done.
5. A silent or unanswered scheduler with no receipt: unreconciled until Abandon.

Jobs are submitted with `--no-requeue`, named by the run ID so a lost submission is found again. An engine run's cancel writes the request the wrapper acts on; `scancel` runs only before the wrapper has started, because it would kill the wrapper before it wrote its receipt.

## Transport and the auth breaker

**The engine reaches each host root over one system `ssh` child, multiplexing every request on it** (`crates/remote/src/transport/`), with orx's [SSH file](#saved-hosts) over the user's own config, agent and keys; orx never reads a key. Requests queue in lanes (control, feed, logs, upload), and cheaper lanes stop dispatching first, so bulk uploads and log pages can never take the slots a cancel needs.

- Idle → Connecting → Live.
- Connecting → Backoff on a network failure.
- Connecting → NeedsAuth on an authentication or host-key failure, a changed route or a dead master.
- Live → Backoff on EOF, a missed reply deadline or a clock jump.
- Backoff → Connecting when the jittered retry, persisted per root, comes due.
- Any state → NeedsAuth when the alias's breaker opens; only Connect clears it.

An OpenResearch box is a key-only host orx rents and forgets once nothing needs it; it has no Connect, so it retries on a tighter schedule and gives a fresh box time to accept its key before the breaker opens (`crates/remote/src/transport/mod.rs`).

**After an authentication failure, no automatic login.** Repeated logins lock accounts and trip MFA, so the breaker is one per SSH alias, shared by its roots and kept in the store. Only the user's Connect closes it, except that on Unix a saved password logs an ended master back in once; a retry resets a key host's backoff and nothing more.

- **First contact is one batch-mode attempt.** Success classifies the alias as a key host, which then connects with no click. A network failure before authentication backs off like any key host. Anything that could have reached authentication marks the host interactive with the breaker open, and a first attempt interrupted by a crash opens the breaker too.
- **Interactive hosts keep an authenticated master on Unix.** Connect relays passphrase, password and host-key prompts to the dashboard or CLI, answering a password from the credential store first ([saved hosts](#saved-hosts)). Key hosts keep none.
- **The route is pinned.** A fingerprint of `ssh -G` covers destination, identity, proxy and host-key settings, and a change opens the breaker until Connect approves it.
- **Background `ssh` never prompts.** It runs without a terminal and with askpass disabled, because a jump host ignores the outer batch mode and would otherwise prompt.

Workspace tunnels and probes take a separate path (`crates/remote/src/ssh.rs`): batch mode over the ControlMaster shared with compute settings, ending at an authentication failure instead of retrying.

**Plain ssh can share an authenticated master.** On OpenSSH 8.4 and later, a live master is published through a managed file, `~/.ssh/openresearch_config`, which the user's SSH config may include; orx never adds that line (`crates/remote/src/ssh/sharing.rs`). A `Match … exec` check selects the socket only while its pinned route matches and the socket exists; without a live master, `ssh` authenticates as usual and never starts an engine login.

**On Windows the SSH service holds the login,** because Win32-OpenSSH cannot multiplex. Connect starts each root's `ssh` inside the detached `orx ssh-service` (`crates/remote/src/ssh/service/hold.rs`), reached on loopback with the token in its owner-only directory, and `orx up` talks to orx-host through it. A restarted or updated server reattaches with no prompt while the control protocol matches; the older orx-host then serves, and wraps new runs, until the login ends. It ends when the user signs out of Windows, Connect replaces it, its route changes, or no server has attached for a long while. Plain `ssh` does not share it.

## Advisory run signals

**Run signals are folded where the log lives.** A native `serve` scans each watched run's log, Slurm jobs' included, for declared `::orx::` records and detected progress, and keeps the fold as a checkpoint in the host root, so the workspace pulls a bounded snapshot instead of the whole log and a finished run keeps its signals after its log is gone. Local runs use the same scanner in process. A connection advertises snapshots by a `signals` field in its summary; against an older `serve` the workspace reads the log through the frozen byte-page API and folds it itself. Answers carry the host's clock, so the workspace knows how current they are. Watchers and stop rules always run on the workspace, and signals never change a run's lifecycle ([FROZEN.md](../crates/orx-host-proto/FROZEN.md)).
