---
name: orx-results
description: "Read run logs and report measured results. Use before summarizing or comparing runs, debugging a failed run, or proposing a next experiment from evidence."
---

## Find the evidence

`orx exp status <expId> --run <runId>` lists the measures a run reported and how
each compares with the parent's run; it is the quick read while a run is live.
The log is the evidence:

```sh
orx runs --experiment <expId>       # run IDs for one experiment
orx logs <runId>                    # where the log is kept, its size, and its end
rg -n 'metric|summary' <log-path>   # search each file it printed
```

For a finished run, `orx logs` prints the log's local file, or several kept
ranges when the middle of a long log isn't on this computer, then the end of
it. The preview is not the result, and truncated output is not evidence of
absence: search or read each printed file with native file tools until the
relevant lines are found. A live run's output stays on its compute host: `orx logs`
prints its size so far and the end of what is available, and `orx exp status`
gives its stage and measures.

## What can you conclude?

Verify the effective configuration and the outcome in the log, including
the trajectory for a long run. A successful exit alone says nothing about
the hypothesis. If a measurement is missing or the comparison is invalid,
say which conclusion that prevents.

Check that the baseline used comparable data, evaluation, hardware and
budget where they matter. Could noise, leakage or a change in the evaluation
explain the gain? Look at examples where the variants disagree. If a proxy
improved, check the effect on the task the researcher cares about before
building on it.

## Share the finding

Lead with what you learned and how it changes the next decision. Include
negative results that narrow the search. Distinguish an observed effect from
your explanation and say what would settle a remaining doubt. Cite the runs
and files next to each claim as the playbook describes.

Show the comparison once, in the form that makes it easiest to judge. A few
examples can explain why an average moved. Reuse an existing run figure or
use `orx-figures` for a new one. Save durable outputs with `orx-reports`.

When you run an experiment, record the finding on its node
(`orx-experiment-tree`). In a solo chat,
`orx milestone "<what changed>"` can request a status report update at a major
turning point. In a swarm the director owns that report.
