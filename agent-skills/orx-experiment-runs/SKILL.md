---
name: orx-experiment-runs
description: "Set up measurements, progress, charts and stop rules. Use before a baseline's first launch, when a flag arrives or when a run's reporting looks wrong."
---

## Before launch

Check that the log will identify the variant, effective configuration and
final measurements. On a long run, report enough along the way to catch a
broken setup. Use existing output where possible. A custom chart can wait.

A run can report directly on stdout.

```text
::orx:: {"phase":"download","step":3,"of":9,"unit":"shards"}
::orx:: {"step":1240,"of":5000,"t":1824.5,"m":{"loss":2.31,"val_bpb":1.17}}
::orx:: {"row":"tasks","m":{"task":"arc_easy","accuracy":0.62}}
```

- `references/progress.md` covers Python, shell, multiple processes and checkpoints.
- `references/patterns.md` extracts measurements from existing log lines.

## Estimate duration and cost

Before using `--estimate`, set a plan with
`orx exp view set <expId> --config plan.json`. Include every stage the
researcher waits through, in order, with totals where known.

```json
{"plan": [{"phase": "install"},
          {"phase": "download", "of": 9, "unit": "shards"},
          {"phase": "train", "of": 5000, "unit": "steps"},
          {"phase": "eval", "of": 22, "unit": "tasks"}]}
```

List a recurring stage each time it occurs, never twice in a row. A run can
replace its inherited plan before the first stage starts, for example when
the code calculates the number of iterations.

```python
orx.plan(["install", {"phase": "train", "of": iterations, "unit": "steps"}, "eval"])
```

## Follow the run

Children inherit the view, patterns, plan and rules. Check what still applies
when the workload changes. See `orx exp view show <runId>` for the data
behind a chart and `orx exp view check <runId>` for missing measurements.
Keep healthy runs going while you fix the display.

- `references/check.md` covers missing data, timing and changes during a run.
- `references/view.md` covers charts, comparisons and worked examples.
- `references/rules.md` covers automatic and manual stops.
- `references/watcher.md` covers watcher briefs and flags. Verify the evidence
  and resolve each flag with `orx exp flag` before ending the turn.
- `references/status-json.md` describes the status fields for scripts.

If a reference isn't available locally, use `orx skill experiment-runs/<name>`.
