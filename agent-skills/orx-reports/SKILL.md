---
name: orx-reports
description: "Write files meant to outlast the chat into the artifacts directory. Use before writing a report, a summary or any other artifact."
---

Reports, figures, and other deliverables appear in this chat's Artifacts panel when you write them into the artifacts directory in your playbook. If a script builds a deliverable in the worktree, move it into that directory before the handoff, or copy it if Git tracks it.

Keep the artifacts directory clean; avoid model checkpoints, rollouts, activations, etc. that are not project-wide that will bloat the artifacts directory.

Use a descriptive filename for each output. For example:

```text
<artifacts-dir>/
  research-summary.md
  literature-review.md
  learning-rate-study/
    learning-rate-study.md
    loss-curves.html
    final-accuracy.svg
```

Read the `orx-figures` module before writing any figure; a default
matplotlib plot does not meet the bar the reports are held to.

Load `orx-results` when the report makes claims derived from run results.

Use relative links within reports, for example
`![Final accuracy](final-accuracy.svg)` from `learning-rate-study.md`.
In the chat handoff, link every finished output with the playbook's file tag
and the full path starting with the artifacts link prefix.
