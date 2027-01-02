# Kaggle via gputty

Run `orx compute kaggle --json` to list connected usernames, enabled hardware
and sessions. The hardware list reports live session metrics when available.
Check each machine's gap and sampledAt before interpreting readings. If
hardwareError is present the monitor could not refresh. Each account has a quota reading with checkedAt (Unix ms),
refreshAt and resources. Used, reserved, remaining and total are hours.
A missing resource or a failed check means unknown. Kaggle normally reports
GPU and TPU allowances only. CPU session state is tracked separately.

Use only the researcher's selected account and enabled hardware.
Never ask for tokens in chat. The researcher connects accounts in Settings →
Compute → Add compute → Kaggle. If the quota is exhausted, report the reset
time. Do not switch accounts or hardware on your own.

```sh
orx exp run <expId> --backend kaggle --flavor USER:cpu --timeout 10m
orx exp status <expId>
orx exp cancel <expId> --reason 'requested by researcher'
```

Replace USER with a listed username and cpu with cpu, gpu or tpu.
A run claims the matching idle OpenResearch session or starts a dedicated
private Kaggle notebook session with internet access. It uploads the committed
snapshot (16 MiB compressed limit) and runs the command from its root.
No local environment secrets are forwarded. Print progress with orx_run or
`::orx::` records. Keep OpenResearch open to collect the logs and release
the session. Use durable storage for checkpoints before exit. The session's
working directory is temporary.

A TPU can wait up to 30 minutes for allocation. CPU and GPU allocation
can take up to 10 minutes. The command timeout applies after allocation.
Cancel from Progress to stop waiting. The Machines menu and Compute settings
show each active OpenResearch session. Open the session for CPU, memory,
disk and available NVIDIA readings. A waiting session has no utilization
sample. TPU duty cycle and memory require a notebook with compatible
`tpu-info dashboard --format json` output.
