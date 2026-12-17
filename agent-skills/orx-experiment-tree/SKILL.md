---
name: orx-experiment-tree
description: "Find previous experiments, plan or change the tree, and decide what to do when a result arrives."
---

## What would change your mind?

Start from the question the researcher cares about. Which comparison would
settle something? Check that the measurement captures the intended effect and
that the baseline is a fair comparison. If you're optimizing a proxy, find a
cheap way to check it against the real task early.

For an empty tree, start with `orx-create` and `references/first-launch.md`.
Otherwise look for related work before repeating it. Include ideas that didn't
work and runs other chats have in flight.

```sh
orx project view --all             # IDs, titles and branches, including archived experiments
orx exp desc <expId>               # why it was tried and what was learned
orx exp status <expId>             # parent, command and latest run
orx runs --experiment <expId>      # earlier attempts on this node
```

On a large tree, filter the listing with related terms (e.g. `rg -i 'rank|score'`)
and follow parents and nearby alternatives. Titles can miss the effect you're
looking for. Read relevant descriptions and verify claims in the logs
(`orx-results`). If you need the reasoning behind a decision, search with
`chats` and `read` the relevant project discussion (`orx-agent-delegation`).

## Run a comparison

The root holds the baseline. Each child inherits its parent's code and run
command. Branch from the code you intend to keep. Alternatives to the same
change are siblings.

```sh
orx create-experiment --parent <parentId> --title "Larger reranker" \
  --description "Will doubling the scorer width put the right paper first more often on real searches?"
```

- Create nodes for experiments. Keep incidental cleanup out of the tree.
- Commit the change on the printed branch (`orx-git`). Keep the command and
  environment fixed across the comparison. Vary code or committed configuration.
- Check the change and the measurement, then launch with `orx exp run <expId>`
  (`orx-compute`). Start independent comparisons as they're ready. While they
  run, prepare the next test or investigate earlier evidence.

## When evidence arrives

Read the relevant runs together, including any that finished while you worked.
Did the result answer the question? Once it did, **preserve that branch**,
even for a regression. Add what you learned and the full run ID to its
description (`references/notes.md`). Further changes go on a child. Repair
an unanswered node in place if you know what went wrong.

Consider what the result changes for the original task. Check a surprising
win, try a different explanation, or drop an exhausted idea. A series of
losses may tell you which assumption to challenge next.

Continue while useful work remains within the request and budget. In a chat,
end the turn when further progress depends on a run. If you need the
researcher's judgment, show the evidence and the choice. When you've answered
the question or reached a limit, explain what you learned and what's uncertain.

## References

If a reference is unavailable, `orx skill experiment-tree/<name>` prints it.

- references/first-launch.md — before the baseline's first run
- references/loop.md — a worked example of changing direction after a result
- references/repair.md — a run failed or ended without answering its question
- references/tree-shape.md — choosing a parent when earlier improvements interact
- references/notes.md — reading or writing an experiment's description
- references/restructure.md — before moving, archiving, unarchiving or deleting an experiment
