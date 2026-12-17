---
name: orx-experiment-tree
description: "Set up a baseline, find prior work, create or organize experiments and decide what to try next."
---

## What's already known?

Look for related experiments, including regressions, archived ideas and work
other chats have in flight. Read the descriptions of nearby alternatives.
For the reasoning behind a decision, search project chats with `chats` and
`read` (`orx-agent-delegation`).

```sh
orx project view --all           # experiment IDs, titles and branches
orx exp desc <expId>             # what was tried and learned
orx exp status <expId>           # parent, command and latest run
orx runs --experiment <expId>    # earlier attempts
```

## Start an empty tree

Use the project's run command. If it's missing, find the training or
evaluation entry point and set it with `orx project edit --run-command '<command>'`.
Create the baseline with `orx create-experiment --title "Baseline"`. Check
its measurements (`orx-experiment-runs`), then launch it as described below.

## Test an idea

Use scratch code for sanity checks. Once you're measuring which approach
works better, you're running an experiment. Put the first comparison on
the tree before tuning it further so the researcher can inspect it.

Branch from the experiment whose code you want to build on. Test alternatives
as siblings under the same parent. A parameter sweep can fit in a single
run. Use `--baseline` for a separate root.

```sh
orx create-experiment --parent <expId> --title "Larger batch" \
  --description "Does doubling the batch improve throughput at the same accuracy?"
```

## Launch

Check out the printed branch and commit any changes (`orx-git`). Keep the
inherited command and environment fixed. Follow `orx-compute` and launch
with `orx exp run <expId>`.

## What did the run settle?

Check the logs (`orx-results`). A regression can answer the question. So can
running out of memory if you're testing whether a model fits. **Once a run
answers the question, leave that branch untouched.** Make further changes
on a child. If no run has answered it, repair the same branch. If the same
failure recurs, pause that line of work until you understand the cause.

Write for someone deciding whether to try this idea again. Read the current
description, keep the original question and prior findings, then add the
comparison, full run IDs and what you learned. Flag any invalid comparison.
`orx exp desc <expId> --set '…'` and `--stdin` replace the entire description.

## Organize the tree

`orx exp move` changes the parent without rebasing the code. Use
`orx exp archive` to hide old work and `orx exp unarchive` to restore it.
Only use `orx exp delete` when the researcher asks for permanent deletion.
