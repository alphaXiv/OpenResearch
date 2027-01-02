---
name: orx-compute
description: "Launch, size, price and stop runs on any backend. Use before any launch or relaunch, when choosing or configuring compute, when a run OOMs, stalls or times out, or for a standalone machine."
---

Launch experiments through `orx exp run`. It submits the experiment branch's
committed code and returns immediately. Direct jobs through a provider,
scheduler or shell bypass tracking. Use the worktree for lightweight checks.

```sh
orx exp status <expId>                 # branch, parent, run command, latest run: stage, estimate, measures
orx exp run <expId>                    # launch on the configured default
orx exp cancel <expId> --reason '…'    # cancel the in-flight run, saying why
orx metrics <runId> [<runId>…]         # what runs logged to Trackio
```

## How much to launch

The default says where a run goes. Take the budget, deadline and share of
the machine from the researcher's instructions. Check `orx runs` for work
already in flight in this project; when hardware is shared, also check
live capacity on the target host or scheduler. Account for GPUs per run,
including jobs that could start together, and respect any separate
concurrency limit. If the allocation is unclear, clarify before scaling up.

When time or spend affects a decision, or the researcher asks, use
`orx exp run <expId> --estimate` with the intended launch options. This needs
a stage plan (`orx-experiment-runs`). Explain material uncertainty, including
timings measured on different hardware. An unknown price doesn't mean free.
Reuse an estimate for comparable runs and consider their combined cost.
If you can't establish that a launch fits the budget, ask before spending.

Launch useful independent experiments as soon as they're ready within those limits.

- A scheduler such as Slurm may queue jobs. Only submit ahead when the
  scheduler enforces the agreed limits and the work will still be useful.
- On local and plain SSH hosts, concurrent runs can contend for the same
  GPU. Serialize GPU work unless you know how resources are isolated.
- On metered backends, each additional run can incur a separate charge.
- A second in-flight run on the same experiment requires `--force`. Reserve
  it for an intentional repeat. If a launch was interrupted, check whether
  it started before retrying.

In a chat, launch ready work before ending your turn. A plan alone won't
wake the chat. When further progress depends on a run, **end your turn**.
Its result wakes the idle chat. Sleeping, polling or calling `wait` or
`orx exp wait` holds up delivery. Check `orx runs` when you return.

Read when:
- references/tracking.md — before logging metrics or reading `ORX_*` variables in a run, and for `orx metrics` or `orx tensorboard`
- references/sizing.md — before choosing GPU or CPU, a shape, or a timeout, or browsing offers
- references/watching.md — subscribing to a run, interim results, monitoring and cancellation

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
- references/kaggle.md — Kaggle via gputty. Read `orx compute kaggle --json` for enabled hardware, remaining quota and sessions before a Kaggle launch.
- references/vercel.md — Vercel Sandbox (`vercel`)
- references/openresearch.md — OpenResearch (`openresearch`)
- references/tinker.md — Tinker (`tinker`)
- references/local.md — this machine (`local`)

Read when:
- references/configuration.md — to configure a backend, test a connection, log in, save credentials, edit SSH aliases, or change custom instructions
- references/instances.md — when the user wants a persistent machine for manual work rather than a run
