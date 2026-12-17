---
name: orx-compute
description: "Launch, size, price and stop runs on any backend. Use before any launch or relaunch, when choosing or configuring compute, when a run OOMs, stalls or times out, or for a standalone machine."
---

Each run uses an immutable snapshot of the experiment branch's recorded commit.
Remote backends receive that snapshot; Tinker extracts it for a local
controller whose SDK sends model operations remotely.

```sh
orx exp status <expId>                 # branch, parent, run command, latest run: stage, estimate, measures
orx exp run <expId>                    # launch on the configured default
orx exp cancel <expId> --reason '…'    # cancel the in-flight run, saying why
orx metrics <runId> [<runId>…]         # what runs logged to Trackio
```

## Launch contract

- **Launch all experiment compute with `orx exp run`.** Never invoke provider
  CLIs, schedulers, raw SSH, or the training command directly: direct jobs are
  untracked and may run code other than the recorded commit. The worktree is
  for editing, Git, orchestration, and lightweight checks.
- **Keep the run command fixed.** Set it once on the baseline (if none exists,
  `orx project edit --run-command '<cmd>'`) and vary code or
  configuration on child branches.
- **Commit before launching.** Uncommitted files are excluded; no backend needs
  a GitHub push.

## How much to launch

The default says where a run goes. Take the budget, deadline and share of
the machine from the researcher's instructions. Check `orx runs` for work
already in flight. Account for GPUs per run, including jobs that could start
together, and respect any separate concurrency limit. Other projects may
share the hardware. If the allocation is unclear, clarify before scaling up.

When time or spend affects a decision, or the researcher asks, use
`orx exp run <expId> --estimate` with the intended launch options. This needs
a stage plan (`orx-experiment-runs`). Explain material uncertainty, including
timings measured on different hardware. An unknown price doesn't mean free.
Reuse an estimate for comparable runs and consider their combined cost.
If you can't establish that a launch fits the budget, ask before spending.

`orx exp run` submits immediately and returns. Launch useful independent
experiments as soon as they're ready, within the agreed limits.

- A scheduler such as Slurm may queue jobs. Only submit ahead when the
  scheduler enforces the agreed limits and the work will still be useful.
- On local and plain SSH hosts, concurrent runs can contend for the same
  GPU. Serialize GPU work unless you know how resources are isolated.
- On metered backends, each additional run can incur a separate charge.
- A second in-flight run on the same experiment requires `--force`. Reserve
  it for an intentional repeat. If a launch was interrupted, check whether
  it started before retrying.

In an OpenResearch chat, results arrive automatically when the chat is idle.
Continue independent work, then **end your turn** when you need a result.
Sleeping, polling or calling `wait` or `orx exp wait` holds up delivery.
Several results can arrive together while other experiments keep running.

Read when:
- references/tracking.md — before logging metrics or reading `ORX_*` variables in a run, and for `orx metrics` or `orx tensorboard`
- references/sizing.md — before choosing GPU or CPU, a shape, or a timeout, or browsing offers
- references/result-messages.md — when a result, attention or cancellation message arrives
- references/watching.md — for a run launched elsewhere, an interim result, or a process watching a run

## Choose the backend, then read one guide

Before using a target, read its configuration and any custom instructions.
Reuse them for related runs unless the setup changes.

```sh
orx compute status --json
orx compute instructions show --json   # machine-wide CUSTOM.md: content, path, revision
```

Missing or blank content means no custom instructions; otherwise read the
section for the selected backend or host. The session playbook states this
project's default, which a bare `orx exp run <expId>` uses. Use another
backend only when the user names one; a connected credential is not a signal
to switch. `orx compute default set` changes this project's default; add
`--machine` only when the user asks for every project. Read exactly one guide, never those for backends you are not using.
If an installed reference cannot be read, `orx skill compute/<name>` prints
`references/<name>.md`.

- references/hf.md — Hugging Face Jobs (`hf`)
- references/modal.md — Modal (`modal`)
- references/k8s.md — Kubernetes (`k8s`), always before creating or editing a manifest
- references/ssh.md — SSH (`ssh`)
- references/slurm.md — Slurm (`slurm`), including `--cpus`, `--mem` and `--flavor cpu`
- references/ray.md — Ray Jobs (`ray`)
- references/vercel.md — Vercel Sandbox (`vercel`)
- references/openresearch.md — OpenResearch (`openresearch`)
- references/tinker.md — Tinker (`tinker`)
- references/local.md — this machine (`local`)

Read when:
- references/configuration.md — to configure a backend, test a connection, log in, save credentials, edit SSH aliases, or change custom instructions
- references/instances.md — when the user wants a persistent machine for manual work rather than a run
