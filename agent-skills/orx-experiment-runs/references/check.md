# Missing measurements and live changes

Compare `orx logs <runId>` with `orx exp view show <runId>`. Collection can
lag behind a live log. An unknown total for setup alone needs no action.

If the log has the data, fix the running experiment with
`orx exp view set <expId>`. Each sibling has its own copy.

- `--pattern` reads the kept log again (`references/patterns.md`).
- `--file` updates the chart on open pages (`references/view.md`).
- `--config` updates the stage plan unless the run declared its own.
  Edits to stop rules apply only to future runs.

Verify the change with `view show`. A measurement the code never prints
needs a code change and a new run. Before restarting, consider what the
current run can still answer, the time already spent and the remaining budget.

## Timing

Stage estimates use the experiment's last timing or its parent's, scaled by
the new total. Different units or a total on only one run prevent comparison.
Check skipped or unplanned stages against the log. A cancelled or failed run
may simply never have reached the later stages.

For a requested training duration, size the workload in code, update the
plan and re-estimate. If the estimate says "at least" or "unknown", measure
the untimed stages before promising a duration or cost.
