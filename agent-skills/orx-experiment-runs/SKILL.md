---
name: orx-experiment-runs
description: "Make a run's progress, measures and view readable. Use before a baseline's first launch, when a flag wakes you, or when a run's progress or chart misleads."
---

## What needs to be in the commit?

Check the entry point and the evaluation path. Make sure the log will identify
the variant and effective configuration, print the measurements needed for
the comparison and give a final summary. For long runs, report intermediate
progress and measures so you can spot a problem while there's time to act.
Use existing output where it suffices.

A custom chart can wait until the first measurements arrive. Children inherit
the command, view, patterns, plan and rules. Check what changes with the
workload. Keep the command fixed.

If a reference beside this skill can't be read,
`orx skill experiment-runs/<path>` prints it, with the path as written here
(`references/examples/sweep.md`) or shortened (`view`, `examples/sweep`).

## Report progress

A run can report directly on stdout.

```text
::orx:: {"phase":"download","step":3,"of":9,"unit":"shards"}
::orx:: {"step":1240,"of":5000,"t":1824.5,"m":{"loss":2.31,"val_bpb":1.17}}
::orx:: {"row":"tasks","m":{"task":"arc_easy","accuracy":0.62}}
```

- `references/progress.md` — the Python helper (`orx skill compute/assets/orx_run.py`), shell scripts, multi-process launches and resuming a checkpoint
- `references/patterns.md` — extract measures from an existing log without changing the code

## Plan a long run or estimate its cost

For a useful time estimate, include every stage the user waits through.
An evaluation inside training is a measure of training if it doesn't have
its own stage. Set the plan with `orx exp view set <expId> --config plan.json`
before using `--estimate`. Include totals you know.

```json
{"plan": [{"phase": "install"},
          {"phase": "download", "of": 9, "unit": "shards"},
          {"phase": "train", "of": 5000, "unit": "steps"},
          {"phase": "eval", "of": 22, "unit": "tasks"}]}
```

When only the run knows a total (iterations from a FLOP budget, files found on
disk), omit it from `plan.json`; the run declares the plan itself once it
knows, before the first stage starts, and its plan replaces the experiment's
for that run:

```python
orx.plan(["install", {"phase": "train", "of": iterations, "unit": "steps"}, "eval"])
```

A stage that recurs is listed again where it recurs, never twice in a row.

- `references/timing.md` — when the user names a duration or a budget, or a stage shows as unplanned, skipped or untimed

## Show what matters

The default view draws the first signal. If it hides the comparison, set a
view that highlights the outcome and any important trade-off. If you can
anticipate a failure, describe it in the watcher's brief. Reserve automatic
stop rules for failures you'd confidently stop on sight.

- `references/view.md` — writing a view, with worked examples
- `references/rules.md` — automatic and manual stops
- `references/watcher.md` — writing a brief or responding to a flag. Verify
  the evidence and resolve the flag with `orx exp flag` before ending the turn.

## Check the data when it matters

Check new reporting once it has data, or investigate if a measurement is
missing or misleading. `orx exp view check <runId>` diagnoses missing signals,
unmatched patterns and differences from the plan. Before describing the card
or a chart, read `orx exp view show <runId>` to see what it collected.

Repair a misleading view, plan or pattern in flight with `orx exp view set`,
then verify with `view show`. Keep healthy runs going through cosmetic issues.
An unknown setup total alone needs no action.

- `references/check.md` — when a missing report needs a code change, when orx warns about reporting at start-up, or for what `view check` and `view show` cover
- `references/live-changes.md` — when the user asks mid-run for another chart or comparison, or the view misleads
- `references/figure-citation.md` — when a message reports a number the run's view shows
- `references/status-json.md` — when a script reads a run's status
