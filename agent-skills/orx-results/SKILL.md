---
name: orx-results
description: "Read run logs and interpret results before reporting a finding, diagnosing a failure or proposing a follow-up."
---

## Check the evidence

`orx exp status <expId> --run <runId>` shows progress and comparisons with
the parent. Verify the actual configuration and outcome with `orx logs <runId>`.
For a live run it shows recent output. For a finished run, search the files
it names. A long log may have gaps, so a missing line in the preview proves
little.

Were the data, evaluation, hardware and budget comparable? Check for noise
and leakage. Look at examples where the variants disagree. If a proxy
improved, check the effect on the task the researcher cares about.

## Share the finding

Explain what changed, what you think explains it and what would settle
any remaining doubt. Record the finding on the experiment
(`orx-experiment-tree`), including negative results.

If the first chart in the run's view shows the result, cite it with
`<run id="<runId>" figure/>`. It follows the live view, so later edits can
change the figure. For a lasting copy, save a standalone figure in Artifacts
(`orx-figures`, `orx-reports`).

At a major turning point in a solo chat, `orx milestone "<what changed>"`
can request a status report update. In a swarm the director owns the report.
