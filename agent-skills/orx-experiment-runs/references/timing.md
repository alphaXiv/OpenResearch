# Timing a run and sizing it to a duration

The bar times each stage by the experiment's own last run of it, else the
parent's, scaled to this run's total; a run that counted the stage in another
unit, or where only one of the two declared a total, times nothing, and the
stage stays untimed. A stage the run reaches outside the plan shows as
unplanned, and a planned stage it passes over, or finishes without, shows as
skipped: both mean the plan is wrong, so fix it. A cancelled or failed run's
later stages are only unreached.

## When the user names a duration or a budget

Use `orx exp run <expId> --estimate` as described in `orx-compute`. A budget
is a ceiling. If a smaller test can answer the question, save the rest.
For a requested training duration, size the workload in code, update its
stage plan and re-estimate. If the estimate says "at least" or "unknown",
identify the untimed stages and calibrate before promising a duration or cost.
