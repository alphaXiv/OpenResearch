# Experiment descriptions: `orx exp desc`

Each experiment node carries a **description** (markdown), the same field
`create-experiment --description` sets. The user reads it at the top of the
experiment's page, so keep it to a few lines:

- **On creation:** why the node exists, the question or hypothesis it tests,
  and the change it makes, in two or three sentences.
- **Once a run answers it:** one or two sentences of what it taught, after the
  why: `Learned: …`. Say what the result means for the next step, not every
  number; the run page shows the measures.

Setup details (datasets, controls, formulas, leakage checks) belong in the code,
the run's printed configuration, or a report (`orx-reports`), not here.

```sh
orx exp desc <expId>                          # print the description to stdout (empty → hint on stderr)
orx exp desc <expId> --set "Is the default LR too high? Set it to 3e-5.

Learned: 3e-5 converges 20% faster with no instability; the next round builds on it."
cat notes.md | orx exp desc <expId> --stdin   # overwrite from stdin
```

- **Read** prints the text to **stdout** (pipe/redirect-friendly); when empty, a
  hint is printed to **stderr** and stdout stays empty.
- **Write** with exactly one of `--set` (inline) or `--stdin` (whole of stdin).
  Passing both is an error. Writing **replaces** the entire description; to
  add the learned line, read first, edit, and write back.
- `<expId>` comes from `orx create-experiment` output or
  `orx project view` (the experiment id, not a run or project id).
