# Experiment descriptions

The description is shared across chats and appears on the experiment page.
Write for someone deciding whether to try this idea again.

On creation, name the question, what changes and why it matters. When the
evidence is in, keep that context and add a few lines about the comparison,
the result and its limits. Keep run IDs in full so another chat can open
the logs, especially when attempts disagree. Record useful negative or
inconclusive findings too.

```sh
orx exp desc <expId>
orx exp desc <expId> --set "Will doubling the scorer width put the right paper first more often on real searches?

Pairwise accuracy rose, but only 61 of 100 queries ranked the right paper
first, down from 68 on the same candidate lists (<runId> vs <baselineRunId>).
Check where the training pairs differ from real queries."
```

`orx exp desc` prints the description to stdout. An empty one prints a hint
to stderr. Both `--set` and `--stdin` **replace the whole description**.
Read it just before writing, preserve earlier findings and other people's
edits, and use only one of the flags.
